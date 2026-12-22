use std::path::PathBuf;
use std::process::ExitCode;

mod agents;
mod review;
mod ui;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use teialo_store::Store;
use teialo_workspace::{SyncOptions, SyncOutcome, Workspace, now_rfc3339};
use teialo_workspace::{compact, proposals};

#[derive(Parser)]
#[command(name = "teialo", version, about = "Layered, provenance-preserving ontology for agents")]
struct Cli {
    /// Workspace root containing teialo.toml.
    #[arg(long, global = true, default_value = ".")]
    root: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create teialo.toml and an empty .ontology/ pack.
    Init {
        /// Git URL of a central pack repository.
        #[arg(long)]
        central: Option<String>,
        /// Pack directory inside the central repository.
        #[arg(long, default_value = "packs/core")]
        central_path: String,
        /// Connect coding agents: claude-code, copilot, generic (comma-separated).
        /// Also works in a repository that already has teialo.toml.
        #[arg(long, value_delimiter = ',')]
        agents: Vec<agents::Agent>,
        /// Also give the agents another tool's MCP server, skill and
        /// instructions, from this TOML file (repeatable; see docs/PLUGINS.md).
        #[arg(long = "extension", value_name = "FILE", requires = "agents")]
        extensions: Vec<PathBuf>,
    },
    /// Fetch every configured source into the local store.
    Sync {
        /// Use the commits in teialo.lock and fail if a git source is unlocked (for CI).
        #[arg(long)]
        locked: bool,
        /// Only sync these source ids.
        #[arg(long = "source")]
        only: Vec<String>,
    },
    /// Show synced sources and pending proposals.
    Status,
    /// Search entities.
    Search {
        query: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Show the resolved view of an entity, with provenance and conflicts.
    Show {
        id: String,
        #[arg(long)]
        as_of: Option<String>,
        /// Print JSON on a terminal too (output that is piped always is).
        #[arg(long)]
        json: bool,
    },
    /// Show relationships around an entity.
    Neighbors {
        id: String,
        #[arg(long, default_value_t = 1)]
        depth: usize,
        #[arg(long, default_value_t = 50)]
        max_edges: usize,
        /// Print JSON on a terminal too (output that is piped always is).
        #[arg(long)]
        json: bool,
    },
    /// Print a compact Markdown digest of the team's agreed context for agents,
    /// or write it to a file (for example a skill reference or AGENTS.md).
    Context {
        /// Longest digest in characters (about four per token). Defaults to
        /// 16000 for the full digest and 2000 for the index.
        #[arg(long)]
        max_chars: Option<usize>,
        /// List fixed known issues too (by default only open ones).
        #[arg(long)]
        fixed_issues: bool,
        /// `full`: every team fact, by section. `index`: one line per key
        /// entity, the rules, open issues and unresolved conflicts, with
        /// pointers to the tools for detail.
        #[arg(long, value_enum, default_value_t = ContextStyle::Full)]
        style: ContextStyle,
        /// With `--style index`: the question to be answered. The entities it
        /// names are listed in full after the index.
        #[arg(long, value_name = "QUESTION")]
        expand_for: Option<String>,
        /// Write here instead of standard output.
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
    /// Review proposals made by agents.
    Proposals {
        #[command(subcommand)]
        action: ProposalAction,
    },
    /// Allow a source to run the command teialo.toml gives it, after you review it.
    Trust {
        /// Source id from teialo.toml.
        source: String,
    },
    /// Write the ontology as a browsable wiki (Obsidian, GitHub).
    Wiki {
        #[command(subcommand)]
        action: WikiAction,
    },
    /// Serve the MCP server over stdio.
    Mcp,
}

/// What `teialo context` prints.
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum ContextStyle {
    Full,
    Index,
}

#[derive(Subcommand)]
enum WikiAction {
    /// Write one page per concept, model, standard and known issue into a folder.
    /// Only pages it generated are replaced or removed.
    Build {
        /// Folder to write, e.g. `docs/ontology`.
        dir: PathBuf,
        /// Write nothing; fail if the folder is out of date (for CI).
        #[arg(long)]
        check: bool,
    },
}

#[derive(Subcommand)]
enum ProposalAction {
    /// List pending proposals.
    List,
    /// Read pending proposals on one screen and accept or reject each
    /// (needs a terminal).
    Review {
        /// Reviewer name recorded with accepted claims (defaults to git user.name).
        #[arg(long)]
        by: Option<String>,
    },
    /// Accept a proposal: append it to the repository pack for you to commit.
    Accept {
        digest: String,
        /// Reviewer name recorded with the claim (defaults to git user.name).
        #[arg(long)]
        by: Option<String>,
    },
    /// Reject a proposal.
    Reject { digest: String },
}

fn reviewer(by: Option<String>) -> Result<String> {
    if let Some(by) = by {
        return Ok(by);
    }
    let output = std::process::Command::new("git").args(["config", "user.name"]).output();
    match output {
        Ok(o) if o.status.success() && !o.stdout.trim_ascii().is_empty() => Ok(String::from_utf8_lossy(o.stdout.trim_ascii()).into_owned()),
        _ => bail!("cannot determine reviewer; pass --by <name>"),
    }
}

fn init(root: &std::path::Path, central: Option<String>, central_path: String, agents: Vec<agents::Agent>, extensions: Vec<PathBuf>) -> Result<()> {
    // Read before anything is written, so a mistake leaves nothing half done.
    let extensions = extensions.iter().map(|path| agents::Extension::read(path)).collect::<Result<Vec<_>>>()?;
    let config = root.join("teialo.toml");
    if config.exists() {
        if agents.is_empty() {
            bail!("{} already exists (to connect agents, pass --agents)", config.display());
        }
        let text = std::fs::read_to_string(&config)?;
        // Parsed, not matched by text: `[ context ]` or a trailing comment
        // is the same table, and a second one would break teialo.toml.
        let parsed: toml::Table = toml::from_str(&text).with_context(|| format!("{} is not valid TOML", config.display()))?;
        let digest = match parsed.get("context").map(|c| c.get("path").and_then(|p| p.as_str())) {
            None => {
                std::fs::write(&config, format!("{}\n\n{}", text.trim_end(), context_section()))?;
                agents::DIGEST_PATH.to_string()
            }
            // Agents are pointed where `teialo sync` actually writes.
            Some(Some(path)) => path.to_string(),
            Some(None) => {
                ui::warning(&format!(
                    "[context] in {} has no `path`, so `teialo sync` writes no digest; add path = {:?}",
                    config.display(),
                    agents::DIGEST_PATH
                ));
                agents::DIGEST_PATH.to_string()
            }
        };
        teialo_workspace::local::ignore_state_dir(root)?;
        return connect_agents(root, &agents, &digest, &extensions);
    }
    let mut text = String::from("[resolution]\nmode = \"priority\"\n");
    if let Some(url) = central {
        text.push_str("priority = [\"repo\", \"central\"]\n\n[[source]]\nid = \"central\"\nlayer = \"central\"\nkind = \"git\"\n");
        // JSON string escapes are valid TOML basic strings.
        text.push_str(&format!("url = {}\npath = {}\n", serde_json::to_string(&url)?, serde_json::to_string(&central_path)?));
    } else {
        text.push_str("priority = [\"repo\"]\n");
    }
    text.push_str("\n[[source]]\nid = \"repo\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \".ontology\"\n");
    text.push('\n');
    text.push_str(&context_section());
    std::fs::create_dir_all(root.join(".ontology"))?;
    std::fs::write(&config, text)?;
    let ignored = teialo_workspace::local::ignore_state_dir(root)?;
    done(&format!(
        "Created {} and .ontology/.{} Commit them, then run `teialo sync`.",
        config.display(),
        if ignored { " Added .teialo/ to .gitignore." } else { "" }
    ));
    note("Each person runs `teialo sync` on their own machine; synced facts stay in .teialo/ and are never committed.");
    connect_agents(root, &agents, agents::DIGEST_PATH, &extensions)
}

/// The `[context]` section: `teialo sync` keeps each person's digest fresh.
fn context_section() -> String {
    format!(
        "# `teialo sync` writes each person's digest of the team's facts here (never committed).\n[context]\npath = {}\n",
        serde_json::to_string(agents::DIGEST_PATH).expect("a string")
    )
}

fn connect_agents(root: &std::path::Path, agents: &[agents::Agent], digest: &str, extensions: &[agents::Extension]) -> Result<()> {
    for agent in agents {
        let written = agents::setup(root, *agent, digest, extensions)?;
        done(&format!("Connected {agent:?}: {}. Commit them.", written.join(", ")));
    }
    if !agents.is_empty() {
        note(&format!("Each person runs `teialo sync` to write their digest to {digest}."));
    }
    Ok(())
}

/// Something the command did.
fn done(text: &str) {
    ui::line("green", "✓", text, text);
}

/// What to know or do next.
fn note(text: &str) {
    ui::line("dim", "·", text, text);
}

/// The proposals waiting for a decision, each with what the ontology says now.
fn pending(workspace: &Workspace, store: &dyn Store) -> Result<Vec<ui::Pending>> {
    let schema = workspace.schema(store)?;
    proposals::pending(store)?
        .into_iter()
        .map(|(digest, request)| {
            let view = workspace.resolver(None).resolve_entity(&request.subject, &store.records_about(&request.subject)?, &schema);
            let current = view.property(&request.predicate).map(|p| match &p.conflict {
                Some(conflict) => &conflict.candidates,
                None => &p.values,
            });
            let current = current.into_iter().flatten().map(|v| format!("{} {}", compact::object(&v.object), compact::sources(v))).collect();
            let warnings = proposals::check_vocabulary(store, &request)?.warnings;
            Ok(ui::Pending { digest, request, current, warnings })
        })
        .collect()
}

/// `teialo proposals review`: the screen, then what is left to do.
fn review(workspace: Workspace, mut store: Box<dyn Store>, by: Option<String>) -> Result<()> {
    use std::io::IsTerminal;
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        bail!("`teialo proposals review` needs a terminal; use `teialo proposals list`, `accept` and `reject`");
    }
    let waiting = pending(&workspace, &*store)?;
    if waiting.is_empty() {
        done("No pending proposals.");
        return Ok(());
    }
    let log = std::rc::Rc::new(std::cell::RefCell::new((Vec::<String>::new(), 0usize)));
    let decided = log.clone();
    let decide = move |digest: &str, decision: review::Decision| -> Result<()> {
        match decision {
            review::Decision::Accept => {
                // Asked for here, so a missing name does not stop a rejection.
                let path = proposals::accept(&workspace, &mut *store, digest, &reviewer(by.clone())?)?;
                decided.borrow_mut().0.push(path);
            }
            review::Decision::Reject => {
                proposals::reject(&*store, digest)?;
                decided.borrow_mut().1 += 1;
            }
        }
        Ok(())
    };
    review::app(waiting, Box::new(decide)).run()?;
    let (accepted, rejected) = &*log.borrow();
    if let Some(path) = accepted.first() {
        done(&format!("Accepted {}. Review and commit {path}.", accepted.len()));
    }
    if *rejected > 0 {
        done(&format!("Rejected {rejected}."));
    }
    Ok(())
}

fn print_json(value: &impl serde::Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

async fn run(cli: Cli) -> Result<ExitCode> {
    if let Command::Init { central, central_path, agents, extensions } = cli.command {
        init(&cli.root, central, central_path, agents, extensions)?;
        return Ok(ExitCode::SUCCESS);
    }
    let workspace = Workspace::load(&cli.root).context("loading workspace")?;
    if let Command::Mcp = cli.command {
        teialo_mcp::serve_stdio(workspace).await?;
        return Ok(ExitCode::SUCCESS);
    }
    if teialo_workspace::local::state_dir_ignored(&workspace.root) == Some(false) {
        ui::warning(".teialo/ is not git-ignored. It holds facts synced with your own access; add `.teialo/` to .gitignore so they are never committed.");
    }
    let mut store = workspace.open_store()?;
    match cli.command {
        Command::Sync { locked, only } => {
            let reports = workspace.sync(&mut store, &SyncOptions { locked, only: (!only.is_empty()).then_some(only) })?;
            let mut failed = false;
            let console = ui::stdout();
            let mut synced = Vec::new();
            for report in reports {
                match report.outcome {
                    SyncOutcome::Synced { version, records } if console.is_some() => {
                        synced.push((report.source_id, records, version.unwrap_or_default()));
                    }
                    SyncOutcome::Synced { version, records } => {
                        println!("synced  {:<16} {records:>6} records  {}", report.source_id, version.unwrap_or_default())
                    }
                    SyncOutcome::Failed { error } => {
                        failed = true;
                        ui::message("bold red", "FAILED ", &format!("{:<16} {error} (previous generation kept)", report.source_id));
                    }
                }
            }
            if let Some(console) = console.filter(|_| !synced.is_empty()) {
                console.print(&ui::synced(&synced));
            }
            // Sources that failed keep their previous generation, so the
            // digest still reflects the best facts available.
            if let Some(path) = &workspace.config.context.path {
                let max_chars = workspace.config.context.max_chars.unwrap_or_else(|| teialo_workspace::digest::DigestOptions::default().max_chars);
                let digest =
                    teialo_workspace::digest::render(&workspace, &store, &teialo_workspace::digest::DigestOptions { max_chars, ..Default::default() })?;
                let target = workspace.root.join(path);
                if let Some(dir) = target.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(&target, digest)?;
                ui::line("green", "✓", &format!("Wrote the digest to {path}"), &format!("wrote   digest           {path}"));
            }
            return Ok(if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS });
        }
        Command::Status => {
            if let Some(console) = ui::stdout() {
                ui::print(&console, ui::status(&store.sources()?, &workspace.disabled, proposals::pending(&*store)?.len(), console.width()));
                return Ok(ExitCode::SUCCESS);
            }
            for s in store.sources()? {
                println!(
                    "{:<16} {:<10} {:<8} {:>6} records  synced {}  {}",
                    s.source_id,
                    format!("{:?}", s.layer).to_lowercase(),
                    s.kind,
                    s.record_count,
                    s.synced_at,
                    s.version.unwrap_or_default()
                );
            }
            for id in &workspace.disabled {
                println!("{id:<16} disabled on this machine (.teialo/local.toml)");
            }
            println!("pending proposals: {}", proposals::pending(&store)?.len());
            println!("External facts reflect this machine's last sync; teammates sync independently.");
        }
        Command::Search { query, limit } => {
            let hits = store.search(&query, limit)?;
            if let Some(console) = ui::stdout() {
                if hits.is_empty() {
                    note(&format!("Nothing matches `{query}`."));
                    return Ok(ExitCode::SUCCESS);
                }
                let (resolver, schema) = (workspace.resolver(Some(now_rfc3339())), workspace.schema(&*store)?);
                let rows = hits.into_iter().map(|hit| {
                    let view = resolver.resolve_entity(&hit.id, &store.records_about(&hit.id)?, &schema);
                    Ok((hit.id, compact::summary(&view), hit.score))
                });
                console.print(&ui::search(&rows.collect::<Result<Vec<_>>>()?));
                return Ok(ExitCode::SUCCESS);
            }
            for hit in hits {
                println!("{:<40} {:.2}", hit.id, hit.score);
            }
        }
        Command::Show { id, as_of, json } => {
            let mut records = store.records_about(&id)?;
            if records.is_empty() {
                bail!("no records about `{id}`");
            }
            records.extend(proposals::pending_records(&store, &id)?);
            let view = workspace.resolver(Some(as_of.unwrap_or_else(now_rfc3339))).resolve_entity(&id, &records, &workspace.schema(&store)?);
            match ui::stdout().filter(|_| !json) {
                Some(console) => console.print(&ui::entity(&view)),
                None => print_json(&view)?,
            }
        }
        Command::Context { max_chars, fixed_issues, style, expand_for, out } => {
            use teialo_workspace::digest::{DigestOptions, DigestStyle, FULL_MAX_CHARS, INDEX_MAX_CHARS};
            if expand_for.is_some() && style != ContextStyle::Index {
                bail!("--expand-for works with --style index");
            }
            let (style, default_max) = match style {
                ContextStyle::Full => (DigestStyle::Full, FULL_MAX_CHARS),
                ContextStyle::Index => (DigestStyle::Index, INDEX_MAX_CHARS),
            };
            let options = DigestOptions { max_chars: max_chars.unwrap_or(default_max), fixed_issues, style, expand_for };
            let digest = teialo_workspace::digest::render(&workspace, &store, &options)?;
            match out {
                Some(path) => {
                    std::fs::write(&path, &digest)?;
                    done(&format!("Wrote {} characters of context to {}", digest.len(), path.display()));
                }
                None => print!("{digest}"),
            }
        }
        Command::Neighbors { id, depth, max_edges, json } => {
            let around = store.neighbors(&id, depth, max_edges)?;
            match ui::stdout().filter(|_| !json) {
                Some(console) => console.print(&ui::neighbors(&around)),
                None => print_json(&around)?,
            }
        }
        Command::Trust { source } => match workspace.trust(&source)? {
            Some(command) => {
                done(&format!("Trusted `{source}` to run {command:?} on this machine. A change to this command in teialo.toml needs trusting again."))
            }
            None => note(&format!("`{source}` runs no command from teialo.toml; nothing to trust.")),
        },
        Command::Proposals { action } => match action {
            ProposalAction::Review { by } => review(workspace, store, by)?,
            ProposalAction::List => {
                if let Some(console) = ui::stdout() {
                    ui::print(&console, ui::proposals(&pending(&workspace, &*store)?));
                    return Ok(ExitCode::SUCCESS);
                }
                for (digest, request) in proposals::pending(&store)? {
                    println!(
                        "{digest}\n  {} {} {}\n  rationale: {}",
                        request.subject,
                        request.predicate,
                        serde_json::to_string(&request.object)?,
                        request.rationale
                    );
                    for warning in proposals::check_vocabulary(&store, &request)?.warnings {
                        println!("  warning: {warning}");
                    }
                }
            }
            ProposalAction::Accept { digest, by } => {
                let path = proposals::accept(&workspace, &mut store, &digest, &reviewer(by)?)?;
                done(&format!("Accepted. Review and commit {path}."));
            }
            ProposalAction::Reject { digest } => {
                proposals::reject(&store, &digest)?;
                done(&format!("Rejected {digest}."));
            }
        },
        Command::Wiki { action: WikiAction::Build { dir, check } } => {
            let files = teialo_workspace::wikibuild::build(&workspace, &store)?;
            let changes = teialo_workspace::wikibuild::write(&dir, &files, check)?;
            let verb = if check { "would write" } else { "wrote" };
            for path in &changes.written {
                println!("{verb:<12} {path}");
            }
            let verb = if check { "would remove" } else { "removed" };
            for path in &changes.removed {
                println!("{verb:<12} {path}");
            }
            done(&format!(
                "{} pages in {}: {} changed, {} removed, {} unchanged",
                files.len(),
                dir.display(),
                changes.written.len(),
                changes.removed.len(),
                changes.unchanged
            ));
            if check && !changes.is_empty() {
                eprintln!("{} is out of date: run `teialo wiki build {}`", dir.display(), dir.display());
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Init { .. } | Command::Mcp => unreachable!("handled above"),
    }
    Ok(ExitCode::SUCCESS)
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(code) => code,
        Err(e) => {
            ui::message("bold red", "error:", &format!("{e:#}"));
            ExitCode::FAILURE
        }
    }
}
