use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

mod add;
mod agents;
mod app;
mod feedback;
mod review;
mod share;
mod ui;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use teialo_workspace::graph::{Acceptance, ExportRequest, LinkKind, SearchRequest, SssomReport};
use teialo_workspace::skos::LeftOut;
use teialo_workspace::{Graph, SyncOptions, SyncOutcome, Workspace, compact};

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
        /// Pack directory inside the central repository (repeatable, the first
        /// one winning a disagreement).
        #[arg(long = "central-path", value_name = "DIR", default_value = "packs/data-modelling")]
        central_paths: Vec<String>,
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
        /// Most hits to show (at most 50).
        #[arg(long, default_value_t = 10)]
        limit: u32,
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
    /// Add facts to your team's pack, in your own words: one, or a file of them.
    /// Shows what would change, then asks.
    ///
    /// teialo add "Refund policy" "Applies to" "Orders under 30 days old" --kind Policy
    Add(add::Args),
    /// Share one source with the other teams, as a file in the folder you share.
    /// Shows what they would get, then asks.
    ///
    /// teialo publish repo
    Publish(share::Publish),
    /// Use what another team published. Shows what it would bring, then asks.
    ///
    /// teialo borrow analytics/repo
    Borrow(share::Borrow),
    /// Say what you make of other teams' facts: check, challenge or rate them.
    /// Alone, lists what has been said about those you borrowed.
    Feedback {
        #[command(subcommand)]
        action: Option<feedback::Action>,
    },
    /// Which of your facts other teams use, how they rate them, and what they challenge.
    Impact,
    /// Check that the code behind recorded facts is still what a person confirmed.
    /// Exits with 1 when some of it changed.
    Check {
        /// You looked, and this fact still holds: its id, as listed.
        #[arg(long, value_name = "ID")]
        confirm: Option<String>,
        /// Where the code is now, e.g. 12-18, if not on the lines it was on.
        #[arg(long, requires = "confirm")]
        lines: Option<String>,
        /// Your name, recorded with a confirmed fact (defaults to git user.name).
        #[arg(long, requires = "confirm")]
        by: Option<String>,
    },
    /// Words that teams count differently: what each means to your team, and
    /// what else it can mean.
    Meanings {
        #[command(subcommand)]
        action: Option<MeaningAction>,
    },
    /// How the terms of different glossaries stand to each other: who linked
    /// them and why, and which links are broken.
    Links {
        #[command(subcommand)]
        action: Option<LinkAction>,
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
    /// Take the facts out in an open format, for other tools.
    ///
    /// teialo export --out ontology.jsonld
    Export {
        #[arg(long, value_enum, default_value_t = ExportFormat::Jsonld)]
        format: ExportFormat,
        /// Only these source ids.
        #[arg(long = "source")]
        only: Vec<String>,
        /// With `--format odcs`, the tables to describe: a table, or a dataset
        /// for all of its tables, by id or name. Repeatable; by default every table.
        #[arg(long)]
        about: Vec<String>,
        /// Write here instead of standard output.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Open the graph in your browser: look things up, add facts, review
    /// proposals and arrange your team's pages. Only this machine can reach it.
    App {
        /// Port to listen on; by default any free one.
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Your name, recorded with what you add and accept (defaults to git user.name).
        #[arg(long)]
        by: Option<String>,
        /// Open the browser too. By default the address is only printed.
        #[arg(long)]
        open: bool,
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

/// What `teialo export` writes.
#[derive(Clone, Copy, clap::ValueEnum)]
enum ExportFormat {
    /// JSON-LD 1.1: one named graph per source, in SKOS, PROV-O and your packs' terms.
    Jsonld,
    /// Your glossary alone, for glossary and catalog tools: SKOS in Turtle.
    /// Says what SKOS has no way to say.
    Skos,
    /// Your data catalogs and datasets, for data portals and catalog tools: DCAT 3
    /// in Turtle, with each catalog you read as one of its own inside.
    /// Says what DCAT has no way to say.
    Dcat,
    /// The links between terms of different glossaries, with who made them and
    /// why: SSSOM as a table.
    Sssom,
    /// A start on a data contract, for a person to finish: ODCS as YAML, with
    /// tables, columns, keys and the terms they stand for. Choose the tables
    /// with `--about`.
    Odcs,
}

#[derive(Subcommand)]
enum WikiAction {
    /// Write one page per entity into a folder, in the sections its packs give (with the data-modelling pack: concepts, models, standards and known issues).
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
enum MeaningAction {
    /// Say what a word means to your team.
    ///
    /// teialo meanings use concept:customer concept:buyer
    Use { word: String, meaning: String },
    /// Go back to the shared default for a word.
    Reset { word: String },
}

#[derive(Subcommand)]
enum LinkAction {
    /// Look for terms of different glossaries that share a name, and suggest a
    /// link for each. Nothing is linked until a person accepts it.
    Suggest,
}

/// How the second term stands to the first.
#[derive(Clone, Copy, clap::ValueEnum)]
enum Kind {
    /// They mean exactly the same.
    Same,
    /// They are close, and not the same.
    Close,
    /// The second is broader.
    Broader,
    /// The second is narrower.
    Narrower,
    Related,
}

impl From<Kind> for LinkKind {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Same => Self::Same,
            Kind::Close => Self::Close,
            Kind::Broader => Self::Broader,
            Kind::Narrower => Self::Narrower,
            Kind::Related => Self::Related,
        }
    }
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
        /// Record this value instead of the proposed one.
        #[arg(long)]
        value: Option<String>,
        /// For a link between two terms: what it is, instead of what was proposed.
        #[arg(long = "as", value_enum, value_name = "KIND")]
        kind: Option<Kind>,
        /// Accept without asking a link that makes more than two terms the same.
        #[arg(long, short)]
        yes: bool,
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

fn init(root: &std::path::Path, central: Option<String>, central_paths: Vec<String>, agents: Vec<agents::Agent>, extensions: Vec<PathBuf>) -> Result<()> {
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
        // The first pack is `central`, and any other is named after its folder.
        let mut ids: Vec<String> = Vec::new();
        for path in &central_paths {
            let folder = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
            // An id has only these characters.
            let named = folder.replace(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'), "-");
            let id = if ids.is_empty() { "central" } else { named.trim_matches('-') };
            if id.is_empty() || id == "repo" || ids.iter().any(|known| known == id) {
                bail!("--central-path {path}: no source can be named `{id}` for it, as that is empty or taken; add it to teialo.toml by hand");
            }
            ids.push(id.to_string());
        }
        // JSON strings and lists of them are valid TOML.
        let priority: Vec<&str> = std::iter::once("repo").chain(ids.iter().map(String::as_str)).collect();
        text.push_str(&format!("priority = {}\n", serde_json::to_string(&priority)?.replace("\",\"", "\", \"")));
        for (id, path) in ids.iter().zip(&central_paths) {
            text.push_str(&format!(
                "\n[[source]]\nid = {}\nlayer = \"central\"\nkind = \"git\"\nurl = {}\npath = {}\n",
                serde_json::to_string(id)?,
                serde_json::to_string(&url)?,
                serde_json::to_string(path)?
            ));
        }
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
fn pending(graph: &Graph) -> Result<Vec<ui::Pending>> {
    let pending = graph.pending_proposals()?.into_iter();
    Ok(pending.map(|p| ui::Pending { digest: p.digest, request: p.request, current: p.current, warnings: p.warnings, code: p.code, link: p.link }).collect())
}

/// `teialo check`: which facts to look at again.
fn check(graph: &Graph) -> Result<ExitCode> {
    use teialo_workspace::{compact, evidence::CodeState};
    let cited = graph.cited()?;
    let again: Vec<_> = cited.iter().filter(|c| c.needs_a_look()).collect();
    let unseen = cited.iter().filter(|c| c.code.iter().any(|e| e.state == CodeState::NoCopy)).count();
    if unseen > 0 {
        note(&format!("{unseen} cite definitions this machine has no copy of, so they were not checked."));
    }
    if again.is_empty() {
        done(&format!("{} recorded facts cite code, and none of it needs another look.", cited.len()));
        return Ok(ExitCode::SUCCESS);
    }
    match ui::stdout() {
        Some(console) => ui::print(&console, ui::cited(&again)),
        None => {
            for fact in &again {
                let value = compact::object(&fact.object).replace('\n', " ");
                println!("{}\n  {} {} {value}", fact.id.as_deref().unwrap_or("-"), fact.subject, compact::predicate(&fact.predicate));
                fact.code.iter().for_each(|code| println!("  code: {}", ui::place(code)));
            }
        }
    }
    note(&format!(
        "{} of {} to look at again. If a fact still holds: `teialo check --confirm <id>` (add `--lines` if it moved). If not, change it in accepted.yaml.",
        again.len(),
        cited.len()
    ));
    Ok(ExitCode::FAILURE)
}

/// `teialo meanings`: each word with every meaning, the team's marked.
fn meanings(graph: &Graph, action: Option<MeaningAction>) -> Result<()> {
    let (word, meaning) = match action {
        Some(MeaningAction::Use { word, meaning }) => (word, Some(meaning)),
        Some(MeaningAction::Reset { word }) => (word, None),
        None => {
            let words = graph.meanings()?;
            if words.is_empty() {
                note(
                    "No word has several meanings. To give one a meaning, link the meaning to the word, for example: teialo add concept:buyer meaning_of concept:customer",
                );
            } else if let Some(console) = ui::stdout() {
                console.print(&ui::meanings(&words));
            } else {
                for word in &words {
                    println!("{}\n  {}", word.word, word.why);
                    word.meanings.iter().for_each(|m| println!("  {} {m}", if word.is_chosen(m) { "*" } else { "-" }));
                }
            }
            return Ok(());
        }
    };
    let path = graph.choose_meaning(&word, meaning.as_deref())?;
    match meaning {
        Some(meaning) => done(&format!("For your team, {word} now means {meaning}. Commit {path}.")),
        None => done(&format!("Removed your team's choice for {word}; the shared default counts, if there is one. Commit {path}.")),
    }
    note("Agents that ask Teialo see it now; the written digest changes at the next `teialo sync`.");
    Ok(())
}

/// `teialo links`: every link, the broken ones first.
fn links(graph: &Graph, action: Option<LinkAction>) -> Result<()> {
    if let Some(LinkAction::Suggest) = action {
        if graph.status()?.sources.is_empty() {
            bail!("nothing is synced yet, so there are no terms to compare; run `teialo sync` first");
        }
        let found = graph.suggest_links()?;
        if found.proposals.is_empty() && found.more > 0 {
            note(&format!(
                "{} for your decision already, so none were added. Decide some, then run it again.",
                if found.waiting == 1 { "1 link waits".into() } else { format!("{} links wait", found.waiting) }
            ));
            return Ok(());
        }
        if found.proposals.is_empty() {
            done("No new links to suggest: no other terms of different glossaries share a name.");
            return Ok(());
        }
        done(&format!("Suggested {}. Nothing is linked until you accept it.", add::count(found.proposals.len(), "link")));
        if found.more > 0 {
            note(&format!(
                "{} for later: decide these, then run it again.",
                if found.more == 1 { "1 more is left".to_string() } else { format!("{} more are left", found.more) }
            ));
        }
        note("Read both definitions: `teialo proposals review`, or Review in `teialo app`.");
        return Ok(());
    }
    let mut links = graph.links()?;
    if links.is_empty() {
        note("No terms are linked. `teialo links suggest` looks for terms of different glossaries that share a name.");
        return Ok(());
    }
    links.sort_by_key(|l| !l.broken());
    match ui::stdout() {
        Some(console) => console.print(&ui::links(&links)),
        None => {
            for link in &links {
                let marks = [(link.broken(), "  BROKEN"), (!link.confirmed, "  not confirmed")];
                let marks: String = marks.into_iter().filter(|(is, _)| *is).map(|(_, mark)| mark).collect();
                println!("{}  {}  {}{marks}", link.from.id, link.kind.words(), link.to.id);
                link.stated.iter().for_each(|s| println!("  {}", ui::safe(&ui::stated(s)).replace('\n', " ")));
            }
        }
    }
    let broken = links.iter().filter(|l| l.broken()).count();
    if broken > 0 {
        ui::warning(&format!(
            "{} to a term that no source here describes any more. Add its source back, or take the link out of your pack.",
            add::count(broken, "link") + if broken == 1 { " goes" } else { " go" }
        ));
    }
    Ok(())
}

/// `teialo proposals accept`, asking first about a link that joins a chain.
fn accept(graph: &Graph, digest: &str, by: Option<String>, value: Option<&str>, kind: Option<LinkKind>, yes: bool) -> Result<()> {
    let by = reviewer(by)?;
    let proposal = graph.pending_proposals()?.into_iter().find(|p| p.digest == digest);
    let link = proposal.and_then(|p| p.link);
    if let Some(link) = &link {
        ui::against(link, kind.unwrap_or(link.kind)).for_each(|w| ui::warning(w));
    }
    let seen = match link {
        Some(link) if kind.unwrap_or(link.kind) == LinkKind::Same && link.same.is_longer() => {
            ui::warning(&format!("{} terms would all mean the same:", link.same.terms.len()));
            for term in &link.same.terms {
                println!("  {} ({})", ui::safe(&term.name()), ui::safe(&term.home()));
            }
            if !yes && !add::ask("Do all of them mean exactly the same?", "accepted")? {
                return Ok(());
            }
            Some(link.same.ids())
        }
        _ => None,
    };
    let path = graph.accept_as(digest, &by, &Acceptance { value, link: kind, seen: seen.as_deref() })?;
    done(&format!("Accepted. Review and commit {path}."));
    Ok(())
}

/// `teialo proposals review`: the screen, then what is left to do.
fn review(graph: Graph, by: Option<String>) -> Result<()> {
    use std::io::IsTerminal;
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        bail!("`teialo proposals review` needs a terminal; use `teialo proposals list`, `accept` and `reject`");
    }
    let waiting = pending(&graph)?;
    if waiting.is_empty() {
        done("No pending proposals.");
        return Ok(());
    }
    let log = std::rc::Rc::new(std::cell::RefCell::new((Vec::<String>::new(), 0usize)));
    let decided = log.clone();
    let decide = move |proposal: &ui::Pending, decision: review::Decision| -> Result<Option<Vec<ui::Pending>>> {
        let (value, link) = match decision {
            review::Decision::Accept(value) => (value, None),
            review::Decision::AcceptAs(kind) => (None, Some(kind)),
            review::Decision::Reject => {
                graph.reject_proposal(&proposal.digest)?;
                decided.borrow_mut().1 += 1;
                return Ok(None);
            }
        };
        let seen = proposal.link.as_ref().map(|l| l.same.ids());
        // Asked for here, so a missing name does not stop a rejection.
        let path = graph.accept_as(&proposal.digest, &reviewer(by.clone())?, &Acceptance { value: value.as_deref(), link, seen: seen.as_deref() })?;
        decided.borrow_mut().0.push(path);
        // One link can make another join more terms than it did.
        proposal.link.is_some().then(|| pending(&graph)).transpose()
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

/// What an export in `standard` could not say, one line each.
struct Lost<'a> {
    standard: &'a str,
    conflicts: &'a [LeftOut],
    own_words: &'a BTreeMap<String, usize>,
    plainer: usize,
    not_now: usize,
    proposals: usize,
}

fn lost(report: &Lost) {
    let facts = |n: usize| format!("{n} fact{}", if n == 1 { "" } else { "s" });
    let standard = report.standard;
    for c in report.conflicts {
        let said = c.written.as_ref().map_or("neither side is written".to_string(), |w| format!("`{w}` is written"));
        let others: Vec<String> = c.left_out.iter().map(|v| format!("`{v}`")).collect();
        ui::warning(&format!("sources disagree on {} of {}: {said}, without {}.", compact::predicate(&c.predicate), c.id, others.join(" or ")));
    }
    if !report.own_words.is_empty() {
        let words: Vec<String> = report.own_words.iter().map(|(p, n)| format!("{} {n}", compact::predicate(p))).collect();
        ui::warning(&format!("{standard} has no word for {}: written in your own, which other tools may pass over.", words.join(", ")));
    }
    if report.plainer > 0 {
        ui::warning(&format!("wrote {} without their dates or details, which {standard} has no place for.", facts(report.plainer)));
    }
    if report.not_now > 0 {
        ui::warning(&format!("left out {} that have ended or not begun.", facts(report.not_now)));
    }
    if report.proposals > 0 {
        ui::warning(&format!("left out {} nobody has accepted yet.", facts(report.proposals)));
    }
}

/// What an SSSOM export could not say, one line each.
fn lost_links(report: &SssomReport) {
    let links = |n: usize| add::count(n, "link");
    if report.broken > 0 {
        ui::warning(&format!("wrote {} to or from a term that no source here describes: broken here, and maybe not elsewhere.", links(report.broken)));
    }
    if !report.own_words.is_empty() {
        let words: Vec<String> = report.own_words.iter().map(|(p, n)| format!("{} {n}", compact::predicate(p))).collect();
        ui::warning(&format!("no standard has a word for {}: written in your own, which other tools may pass over.", words.join(", ")));
    }
    if report.plainer > 0 {
        ui::warning(&format!("wrote {} without their dates or details, which SSSOM has no place for.", links(report.plainer)));
    }
    if report.not_now > 0 {
        ui::warning(&format!("left out {} that have ended or not begun.", links(report.not_now)));
    }
    if report.proposals > 0 {
        ui::warning(&format!("left out {} nobody has accepted yet.", links(report.proposals)));
    }
    if report.unlicensed {
        ui::warning("SSSOM asks for a licence, and none is set: put the address of yours in `license` under [export] in teialo.toml.");
    }
}

/// `teialo export`: the file, then what is in it and what is not.
fn export(graph: &Graph, format: ExportFormat, only: Vec<String>, about: &[String], out: Option<PathBuf>) -> Result<()> {
    if !about.is_empty() && !matches!(format, ExportFormat::Odcs) {
        bail!("--about works with --format odcs");
    }
    let request = ExportRequest { sources: (!only.is_empty()).then_some(only), base: None };
    // Whole before it is written: a request that fails leaves the old file.
    let mut text = Vec::new();
    let facts = |n: usize| format!("{n} fact{}", if n == 1 { "" } else { "s" });
    let (withheld, total, table): (usize, usize, (_, BTreeMap<String, usize>)) = match format {
        ExportFormat::Jsonld => {
            let report = graph.export_jsonld(&request, &mut text)?;
            (report.withheld, report.sources.values().sum(), (ui::exported(&report.sources), report.sources))
        }
        ExportFormat::Skos => {
            let report = graph.export_skos(&request, &mut text)?;
            if report.terms == 0 {
                bail!("there are no terms to export: no type that maps to `skos:Concept` has any (the catalog-glossary and data-modelling packs map theirs)");
            }
            lost(&Lost {
                standard: "SKOS",
                conflicts: &report.conflicts,
                own_words: &report.own_words,
                plainer: report.plainer,
                not_now: report.not_now,
                proposals: report.proposals,
            });
            let glossary = BTreeMap::from([("terms".to_string(), report.terms), ("glossaries".to_string(), report.glossaries)]);
            (report.withheld, report.facts, (ui::counted(&glossary), glossary))
        }
        ExportFormat::Dcat => {
            let report = graph.export_dcat(&request, &mut text)?;
            if report.catalogs + report.datasets + report.services == 0 {
                bail!(
                    "there are no datasets to export: no type that maps to `dcat:Dataset` or `dcat:Catalog` has any (the catalog-glossary and data-modelling packs map theirs)"
                );
            }
            lost(&Lost {
                standard: "DCAT",
                conflicts: &report.conflicts,
                own_words: &report.own_words,
                plainer: report.plainer,
                not_now: report.not_now,
                proposals: report.proposals,
            });
            if !report.not_described.is_empty() {
                let links: Vec<String> = report.not_described.iter().map(|(p, n)| format!("{} {n}", compact::predicate(p))).collect();
                ui::warning(&format!(
                    "left out links to what is not in the file, such as columns: {}. DCAT describes datasets, not what is inside them.",
                    links.join(", ")
                ));
            }
            if report.other_terms > 0 {
                ui::warning(&format!("left out {} that no dataset uses: `--format skos` writes your whole glossary.", add::count(report.other_terms, "term")));
            }
            let mut catalog = BTreeMap::from([("catalogs".to_string(), report.catalogs), ("datasets".to_string(), report.datasets)]);
            if report.services > 0 {
                catalog.insert("services".into(), report.services);
            }
            (report.withheld, report.facts, (ui::counted(&catalog), catalog))
        }
        ExportFormat::Sssom => {
            let report = graph.export_sssom(&request, &mut text)?;
            if report.links == 0 {
                bail!("there are no links to export: `teialo links suggest` looks for terms of different glossaries that share a name");
            }
            lost_links(&report);
            let links = BTreeMap::from([("links".to_string(), report.links)]);
            (report.withheld, report.links, (ui::counted(&links), links))
        }
        ExportFormat::Odcs => {
            let report = graph.export_odcs(&request, about, &mut text)?;
            if report.tables == 0 {
                bail!("there are no tables to write a contract about: no source here describes any");
            }
            lost(&Lost {
                standard: "ODCS",
                conflicts: &report.conflicts,
                own_words: &BTreeMap::new(),
                plainer: 0,
                not_now: report.not_now,
                proposals: report.proposals,
            });
            if !report.not_described.is_empty() {
                let words: Vec<String> = report.not_described.iter().map(|(p, n)| format!("{} {n}", compact::predicate(p))).collect();
                ui::warning(&format!(
                    "left out what a contract has no place for, what not all of its tables share, or what leads to a table that is not in it: {}.",
                    words.join(", ")
                ));
            }
            ui::warning(&format!("this is a start, not a contract. Still to add by a person: {}.", report.to_finish.join("; ")));
            let held = BTreeMap::from([("tables", report.tables), ("columns", report.columns), ("term links", report.terms)].map(|(k, n)| (k.to_string(), n)));
            (report.withheld, report.tables, (ui::counted(&held), held))
        }
    };
    if withheld > 0 {
        ui::warning(&format!("left out {}: `onto:scope` limits who may read them.", facts(withheld)));
    }
    let Some(path) = out else {
        use std::io::Write;
        std::io::stdout().write_all(&text)?;
        return Ok(());
    };
    std::fs::write(&path, &text).with_context(|| format!("writing {}", path.display()))?;
    match ui::stdout() {
        Some(console) => console.print(&table.0),
        None => table.1.iter().for_each(|(id, n)| println!("exported {id:<16} {n:>6}")),
    }
    let what = match format {
        ExportFormat::Sssom => add::count(total, "link"),
        ExportFormat::Odcs => format!("a draft contract for {}", add::count(total, "table")),
        _ => facts(total),
    };
    done(&format!("Wrote {what} to {}.", path.display()));
    note(match format {
        ExportFormat::Jsonld => "It holds what was synced with your own access, and reviewers' names: share it only with people who may see both.",
        ExportFormat::Skos => {
            "It holds what was synced with your own access: share it only with people who may see that. SKOS cannot say who stated a fact or how sure they are; `--format jsonld` keeps that."
        }
        ExportFormat::Dcat => {
            "It holds what was synced with your own access, and names your sources: share it only with people who may see both. DCAT cannot say how sure a source is; `--format jsonld` keeps that."
        }
        ExportFormat::Sssom => "It names who made and reviewed each link: share it only with people who may see that.",
        ExportFormat::Odcs => {
            "It holds what was synced with your own access: share it only with people who may see that. A contract that is a draft is not read back as fact."
        }
    });
    if graph.workspace().config.export.base.is_none() {
        note("Its names mean nothing outside this workspace. To publish it, set `base` under [export] in teialo.toml to an address your team controls.");
    }
    Ok(())
}

fn print_json(value: &impl serde::Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

async fn run(cli: Cli) -> Result<ExitCode> {
    if let Command::Init { central, central_paths, agents, extensions } = cli.command {
        init(&cli.root, central, central_paths, agents, extensions)?;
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
    let graph = Graph::open(workspace)?;
    if let Command::App { port, by, open } = cli.command {
        app::serve(graph, reviewer(by)?, port, open).await?;
        return Ok(ExitCode::SUCCESS);
    }
    let workspace = graph.workspace();
    match cli.command {
        Command::Sync { locked, only } => {
            let linked = graph.links()?;
            let reports = graph.sync(&SyncOptions { locked, only: (!only.is_empty()).then_some(only) })?;
            let mut failed = false;
            let console = ui::stdout();
            let (mut synced, mut told) = (Vec::new(), Vec::new());
            for report in reports {
                match report.outcome {
                    SyncOutcome::Synced { version, records, notes } if console.is_some() => {
                        told.extend(notes.into_iter().map(|n| format!("{}: {n}", report.source_id)));
                        synced.push((report.source_id, records, version.unwrap_or_default()));
                    }
                    SyncOutcome::Synced { version, records, notes } => {
                        told.extend(notes.into_iter().map(|n| format!("{}: {n}", report.source_id)));
                        println!("synced  {:<16} {records:>6} records  {}", report.source_id, version.unwrap_or_default())
                    }
                    SyncOutcome::Failed { error, .. } => {
                        failed = true;
                        ui::message("bold red", "FAILED ", &format!("{:<16} {error} (previous generation kept)", report.source_id));
                    }
                }
            }
            if let Some(console) = console.filter(|_| !synced.is_empty()) {
                console.print(&ui::synced(&synced));
            }
            told.extend(teialo_workspace::links::lost(&linked, &graph.links()?, workspace));
            told.extend(graph.gather_feedback()?);
            told.iter().for_each(|text| ui::warning(text));
            // Sources that failed keep their previous generation, so the
            // digest still reflects the best facts available.
            if let Some(path) = &workspace.config.context.path {
                let max_chars = workspace.config.context.max_chars.unwrap_or_else(|| teialo_workspace::digest::DigestOptions::default().max_chars);
                let digest = graph.digest(&teialo_workspace::digest::DigestOptions { max_chars, ..Default::default() })?;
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
            let (sources, pending) = graph.read(|_, store| Ok((store.sources()?, store.proposals(Some(teialo_store::ProposalStatus::Pending))?.len())))?;
            if let Some(console) = ui::stdout() {
                ui::print(&console, ui::status(&sources, &workspace.disabled, pending, console.width()));
                return Ok(ExitCode::SUCCESS);
            }
            for s in sources {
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
            println!("pending proposals: {pending}");
            println!("External facts reflect this machine's last sync; teammates sync independently.");
        }
        Command::Search { query, limit } => {
            let hits = graph.search(SearchRequest { query: query.clone(), limit: Some(limit), ..Default::default() })?.hits;
            if let Some(console) = ui::stdout() {
                if hits.is_empty() {
                    note(&format!("Nothing matches `{query}`."));
                    return Ok(ExitCode::SUCCESS);
                }
                let rows: Vec<_> = hits.into_iter().map(|hit| (hit.id, hit.summary, hit.score)).collect();
                console.print(&ui::search(&rows));
                return Ok(ExitCode::SUCCESS);
            }
            for hit in hits {
                println!("{:<40} {:.2}", hit.id, hit.score);
            }
        }
        Command::Show { id, as_of, json } => {
            let Some(view) = graph.view(&id, as_of)? else {
                bail!("no records about `{id}`");
            };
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
            let digest = graph.digest(&options)?;
            match out {
                Some(path) => {
                    std::fs::write(&path, &digest)?;
                    done(&format!("Wrote {} characters of context to {}", digest.len(), path.display()));
                }
                None => print!("{digest}"),
            }
        }
        Command::Neighbors { id, depth, max_edges, json } => {
            let around = graph.neighbors(&id, depth, max_edges)?;
            match ui::stdout().filter(|_| !json) {
                Some(console) => console.print(&ui::neighbors(&around)),
                None => print_json(&around)?,
            }
        }
        Command::Add(args) => return add::run(&graph, args),
        Command::Publish(args) => return share::publish(&graph, args),
        Command::Borrow(args) => return share::borrow(&graph, args),
        Command::Feedback { action } => return feedback::run(&graph, action),
        Command::Impact => return feedback::impact(&graph),
        Command::Trust { source } => match workspace.trust(&source)? {
            Some(command) => {
                done(&format!("Trusted `{source}` to run {command:?} on this machine. A change to this command in teialo.toml needs trusting again."))
            }
            None => note(&format!("`{source}` runs no command from teialo.toml; nothing to trust.")),
        },
        Command::Meanings { action } => meanings(&graph, action)?,
        Command::Links { action } => links(&graph, action)?,
        Command::Check { confirm: Some(id), lines, by } => {
            let path = graph.confirm_cited(&id, &reviewer(by)?, lines.as_deref())?;
            done(&format!("Confirmed. Review and commit {path}."));
        }
        Command::Check { confirm: None, .. } => return check(&graph),
        Command::Proposals { action } => match action {
            ProposalAction::Review { by } => review(graph, by)?,
            ProposalAction::List => {
                if let Some(console) = ui::stdout() {
                    ui::print(&console, ui::proposals(&pending(&graph)?));
                    return Ok(ExitCode::SUCCESS);
                }
                for ui::Pending { digest, request, warnings, code, link, .. } in pending(&graph)? {
                    println!(
                        "{digest}\n  {} {} {}\n  rationale: {}",
                        request.subject,
                        request.predicate,
                        serde_json::to_string(&request.object)?,
                        request.rationale
                    );
                    for code in &code {
                        println!("  code: {}", ui::place(code));
                    }
                    if let Some(link) = &link {
                        for term in [&link.from, &link.to] {
                            let means = ui::safe(term.definition.as_deref().unwrap_or("no definition")).replace('\n', " ");
                            println!("  term: {} ({}): {means}", ui::safe(&term.name()), ui::safe(&term.home()));
                        }
                        if link.kind == LinkKind::Same && link.same.is_longer() {
                            println!("  all the same: {}", link.same.ids().join(", "));
                        }
                        for warning in ui::against(link, link.kind) {
                            println!("  warning: {}", ui::safe(warning));
                        }
                    }
                    for warning in warnings {
                        println!("  warning: {warning}");
                    }
                }
            }
            ProposalAction::Accept { digest, by, value, kind, yes } => accept(&graph, &digest, by, value.as_deref(), kind.map(Into::into), yes)?,
            ProposalAction::Reject { digest } => {
                graph.reject_proposal(&digest)?;
                done(&format!("Rejected {digest}."));
            }
        },
        Command::Wiki { action: WikiAction::Build { dir, check } } => {
            let files = graph.wiki_pages()?;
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
        Command::Export { format, only, about, out } => export(&graph, format, only, &about, out)?,
        Command::Init { .. } | Command::App { .. } | Command::Mcp => unreachable!("handled above"),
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
