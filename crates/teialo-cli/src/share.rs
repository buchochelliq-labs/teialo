//! `teialo publish` and `teialo borrow`: facts between teams, as files in a
//! place they share. Both say what they would do, then ask.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, bail};
use teialo_workspace::sharing::Loan;
use teialo_workspace::{Graph, SyncOptions, SyncOutcome, Workspace};

use crate::{add, done, note, ui};

#[derive(clap::Args)]
pub struct Publish {
    /// The one source to share, by its id in teialo.toml.
    source: String,
    /// The folder the teams share (by default `shared` under [team]).
    #[arg(long, value_name = "FOLDER")]
    to: Option<PathBuf>,
    /// Share a source that is synced with your own access: you know the other
    /// teams may see all of it.
    #[arg(long)]
    own_access: bool,
    /// Publish without asking.
    #[arg(long, short, conflicts_with = "dry_run")]
    yes: bool,
    /// Only show what would be shared.
    #[arg(long)]
    dry_run: bool,
}

#[derive(clap::Args)]
pub struct Borrow {
    /// What to borrow: `team/source` in the shared folder, or a file. Without
    /// it, lists what the other teams have published.
    from: Option<String>,
    /// Borrow without asking.
    #[arg(long, short, conflicts_with = "dry_run")]
    yes: bool,
    /// Only show what it would bring.
    #[arg(long)]
    dry_run: bool,
}

fn show(kinds: &[teialo_workspace::sharing::Kind], head: &str) {
    match ui::stdout() {
        Some(console) => console.print(&ui::kinds(kinds, head)),
        None => {
            for kind in kinds {
                println!("{}: {} ({})", ui::safe(&kind.name).replace('\n', " "), kind.things.len(), ui::some(&kind.things, usize::MAX));
            }
        }
    }
}

pub fn publish(graph: &Graph, args: Publish) -> Result<ExitCode> {
    let plan = match graph.plan_publication(&args.source, args.to.as_deref(), args.own_access) {
        Ok(plan) => plan,
        Err(error) if !args.own_access && graph.plan_publication(&args.source, args.to.as_deref(), true).is_ok() => {
            bail!("{error}. If they may, pass --own-access")
        }
        Err(error) => return Err(error.into()),
    };
    show(&plan.kinds, "What the other teams get");
    if plan.withheld > 0 {
        ui::warning(&format!("leaves out {}: `onto:scope` limits who may read them. The file does not say so.", add::count(plan.withheld, "fact")));
    }
    if plan.proposals > 0 {
        ui::warning(&format!("leaves out {} nobody has accepted yet.", add::count(plan.proposals, "fact")));
    }
    let path = plan.path.display();
    if plan.unchanged {
        done(&format!("{path} already says all of this, as version {}; nothing to publish.", plan.version));
        return Ok(ExitCode::SUCCESS);
    }
    ui::warning("copies cannot be recalled. Whoever can read that folder can read these facts, and whoever can write there can change them.");
    let what = format!("{} as version {} of {}/{}", add::count(plan.facts, "fact"), plan.version, plan.team.id, plan.source);
    if args.dry_run {
        note(&format!("Would publish {what}. Nothing was written."));
        return Ok(ExitCode::SUCCESS);
    }
    if !args.yes && !add::ask(&format!("Publish {what}, from {}?", plan.team.name), "published")? {
        return Ok(ExitCode::SUCCESS);
    }
    graph.publish(&plan)?;
    done(&format!("Published {what} to {path}."));
    note("If that folder is a repository, commit and push it: the other teams have the facts after their next sync.");
    Ok(ExitCode::SUCCESS)
}

pub fn borrow(graph: &Graph, args: Borrow) -> Result<ExitCode> {
    let Some(from) = args.from else { return offers(graph) };
    let loan = graph.look_at_loan(&from)?;
    let team = &loan.header.team;
    show(&loan.kinds, &format!("What {} published", ui::safe(team)));
    if !loan.shared.is_empty() {
        let own = if loan.shared.len() == 1 { "is" } else { "are" };
        note(&format!(
            "{} {own} in your graph already, and the same id means the same thing: {}.",
            add::count(loan.shared.len(), "thing"),
            ui::some(&loan.shared, 8)
        ));
    }
    if !loan.disagreements.is_empty() {
        ui::warning(&format!("you and {team} would disagree on {}. Both sides are kept, and shown as a disagreement.", ui::some(&loan.disagreements, 8)));
    }
    if !loan.settings.is_empty() {
        note(&format!("How {team} sets up {} is not used here unless you list it in `adopt`.", ui::some(&loan.settings, 8)));
    }
    let what = format!("{} from {team} (version {}, as they were on {})", add::count(loan.facts, "fact"), loan.header.version, loan.header.day());
    if args.dry_run {
        note(&format!("Would borrow {what}. Nothing was written."));
        return Ok(ExitCode::SUCCESS);
    }
    if !args.yes && !add::ask(&format!("Borrow {what}?"), "borrowed")? {
        return Ok(ExitCode::SUCCESS);
    }
    start(graph, &loan)?;
    done(&format!("Borrowed {what} as {}. `teialo sync` gets newer versions. Commit teialo.toml to share it with your team.", loan.id));
    Ok(ExitCode::SUCCESS)
}

/// Add the loan to `teialo.toml` and sync it. The graph that has it.
pub fn start(graph: &Graph, loan: &Loan) -> Result<Graph> {
    graph.borrow_facts(loan)?;
    let graph = graph.with_workspace(Workspace::load(&graph.workspace().root)?);
    for report in graph.sync(&SyncOptions { only: Some(vec![loan.id.clone()]), ..Default::default() })? {
        if let SyncOutcome::Failed { error, .. } = report.outcome {
            bail!("`{}` is in teialo.toml, but did not sync: {error}", loan.id);
        }
    }
    Ok(graph)
}

fn offers(graph: &Graph) -> Result<ExitCode> {
    let offers = graph.offers()?;
    if offers.is_empty() {
        done("No other team has published anything in the shared folder.");
        return Ok(ExitCode::SUCCESS);
    }
    match ui::stdout() {
        Some(console) => console.print(&ui::offers(&offers)),
        None => offers.iter().for_each(|o| {
            let what = o.header.as_ref().map(|h| format!("{} facts  version {}  {}  {}", h.facts, h.version, h.day(), ui::safe(&h.team)));
            println!("{:<24} {}  {}", ui::safe(&o.id), what.unwrap_or_else(|| "damaged".into()), ui::state(o));
        }),
    }
    for (offer, problem) in offers.iter().filter_map(|o| Some((o, o.problem.as_ref()?))) {
        ui::warning(&format!("{}: {problem}", offer.id));
    }
    note("`teialo borrow <team/source>` shows what one would bring, then asks.");
    Ok(ExitCode::SUCCESS)
}
