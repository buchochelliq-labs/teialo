//! `teialo feedback` and `teialo impact`: what teams say of each other's facts.

use std::process::ExitCode;

use anyhow::{Result, bail};
use teialo_workspace::Graph;
use teialo_workspace::feedback::{By, Impact, Problem, Target, Verdict, Votes, Waiting, publishers};

use crate::{add, done, note, ui};

/// Which fact: a thing and what is said of it, by name or id.
#[derive(clap::Args)]
pub struct Which {
    /// The thing, e.g. "Customer" or concept:customer.
    thing: String,
    /// What the fact says about it, e.g. definition.
    says: String,
    /// The value, if it has several; or the team and source, as in analytics/repo.
    #[arg(long)]
    value: Option<String>,
}

#[derive(clap::Subcommand)]
pub enum Action {
    /// Your team looked at another team's fact, and it holds.
    ///
    /// teialo feedback check Customer definition
    Check {
        #[command(flatten)]
        which: Which,
        /// Say it without asking.
        #[arg(long, short)]
        yes: bool,
    },
    /// Another team's fact is wrong, or out of date. They get your reason.
    ///
    /// teialo feedback challenge Customer definition "Refunds no longer count" --out-of-date
    Challenge {
        #[command(flatten)]
        which: Which,
        /// One line, for the other teams and their agents. Leave out people's names.
        reason: String,
        /// It was right once.
        #[arg(long)]
        out_of_date: bool,
        /// Say it without asking.
        #[arg(long, short)]
        yes: bool,
    },
    /// Your own fact was challenged, and you keep it. Everyone sees both reasons.
    /// To correct it instead, change it and publish again.
    Keep {
        #[command(flatten)]
        which: Which,
        /// One line, for the other teams and their agents. Leave out people's names.
        reason: String,
        /// Say it without asking.
        #[arg(long, short)]
        yes: bool,
    },
    /// Take back what your team said about a fact.
    Withdraw {
        #[command(flatten)]
        which: Which,
        /// Do it without asking.
        #[arg(long, short)]
        yes: bool,
    },
    /// Say whether another team's fact helped you. It waits here until you send it.
    #[command(group(clap::ArgGroup::new("rating").required(true)))]
    Rate {
        #[command(flatten)]
        which: Which,
        #[arg(long, group = "rating")]
        helped: bool,
        #[arg(long, group = "rating")]
        did_not_help: bool,
    },
    /// Share the counts and ratings that wait on this machine. Shows them, then asks.
    Send {
        /// Share without asking.
        #[arg(long, short, conflicts_with = "dry_run")]
        yes: bool,
        /// Only show them.
        #[arg(long)]
        dry_run: bool,
    },
}

/// The one fact a person means.
fn pick(graph: &Graph, which: &Which, own: bool) -> Result<Target> {
    let mut found = graph.facts_to_judge(&which.thing, Some(&which.says), own)?;
    if let Some(value) = &which.value {
        found.retain(|t| t.value.to_lowercase() == value.to_lowercase() || t.fact.source == *value);
    }
    let whose = if own { "your team" } else { "another team" };
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => {
            let mut says: Vec<String> =
                graph.facts_to_judge(&which.thing, None, own)?.iter().map(|t| teialo_workspace::compact::predicate(&t.predicate).to_string()).collect();
            says.dedup();
            match says.is_empty() {
                true => bail!("{whose} says nothing about `{}` here", which.thing),
                false => bail!("{whose} does not say that about `{}`. It says: {}", which.thing, says.join(", ")),
            }
        }
        _ => {
            let values: Vec<String> = found.iter().map(|t| format!("  --value {:?}   ({})", ui::safe(&t.value), t.fact.source)).collect();
            bail!("which one? Add one of these, or the source:\n{}", values.join("\n"))
        }
    }
}

fn sentence(t: &Target) -> String {
    format!("{}, {}: {} ({})", t.label, teialo_workspace::compact::predicate(&t.predicate), t.value, t.fact.source)
}

fn say(graph: &Graph, target: Target, verdict: Verdict, what: &str, said: &str, yes: bool) -> Result<ExitCode> {
    note(&sentence(&target));
    if !yes && !add::ask(&format!("{what}? The other teams and their agents see it."), "said")? {
        return Ok(ExitCode::SUCCESS);
    }
    graph.judge(&target.fact, &verdict)?;
    done(&format!("{said}. The other teams see it after their next sync."));
    note("If the shared folder is a repository, commit and push it.");
    Ok(ExitCode::SUCCESS)
}

pub fn run(graph: &Graph, action: Option<Action>) -> Result<ExitCode> {
    match action {
        None => overview(graph),
        Some(Action::Check { which, yes }) => {
            say(graph, pick(graph, &which, false)?, Verdict::Checked, "Mark it as checked by your team", "Marked as checked by your team", yes)
        }
        Some(Action::Challenge { which, reason, out_of_date, yes }) => {
            let problem = if out_of_date { Problem::OutOfDate } else { Problem::Wrong };
            let what = format!("Challenge it as {}", problem.words());
            say(graph, pick(graph, &which, false)?, Verdict::Challenged { problem, reason }, &what, &format!("Challenged as {}", problem.words()), yes)
        }
        Some(Action::Keep { which, reason, yes }) => say(graph, pick(graph, &which, true)?, Verdict::Kept { reason }, "Keep it as it is", "Kept as it is", yes),
        Some(Action::Withdraw { which, yes }) => {
            let target = pick(graph, &which, false).or_else(|error| pick(graph, &which, true).map_err(|_| error))?;
            say(graph, target, Verdict::Withdrawn, "Take back what your team said", "Taken back", yes)
        }
        Some(Action::Rate { which, helped, .. }) => {
            let target = pick(graph, &which, false)?;
            graph.rate(std::slice::from_ref(&target.fact), By::Person, helped)?;
            done(&format!("Noted that it {}: {}.", if helped { "helped" } else { "did not help" }, sentence(&target)));
            note("It stays on this machine until `teialo feedback send`.");
            Ok(ExitCode::SUCCESS)
        }
        Some(Action::Send { yes, dry_run }) => send(graph, yes, dry_run),
    }
}

/// `3 of 4`, or nothing if nobody said.
pub fn votes(votes: Votes) -> String {
    match votes.helped.saturating_add(votes.did_not_help) {
        0 => String::new(),
        all => format!("{} of {all}", votes.helped),
    }
}

/// What waits here, in a few words.
fn waits(waiting: &Waiting) -> String {
    let all = || waiting.facts.values().flat_map(|f| f.values());
    let returned: u64 = all().map(|s| s.returned()).sum();
    let rated: u64 = all().map(|s| s.agents.helped + s.agents.did_not_help + s.people.helped + s.people.did_not_help).sum();
    format!(
        "{} from {}: given to agents {}, rated {}",
        add::count(all().count(), "fact"),
        publishers(&waiting.facts),
        add::count(returned as usize, "time"),
        add::count(rated as usize, "time")
    )
}

fn overview(graph: &Graph) -> Result<ExitCode> {
    let (said, waiting) = (graph.impact(false)?, graph.waiting_feedback()?);
    if said.facts.is_empty() {
        done("Nobody has said anything about the facts you borrowed.");
    } else {
        show(&said);
    }
    if !waiting.is_empty() {
        note(&format!("Not shared yet: {}. `teialo feedback send` shares it.", waits(&waiting)));
    }
    Ok(ExitCode::SUCCESS)
}

fn send(graph: &Graph, yes: bool, dry_run: bool) -> Result<ExitCode> {
    let waiting = graph.waiting_feedback()?;
    if waiting.is_empty() {
        done("Nothing waits here to be shared.");
        if !graph.workspace().config.team.usage {
            note("Which borrowed facts agents are given is not counted. To count it, add `usage = true` to [team] in teialo.toml.");
        }
        return Ok(ExitCode::SUCCESS);
    }
    note(&format!("{}.", waits(&waiting)));
    note("The other teams get each fact, your team's name and the totals by day. Never a question, an answer or a person.");
    if dry_run {
        note("Nothing was written.");
        return Ok(ExitCode::SUCCESS);
    }
    if !yes && !add::ask("Share it?", "shared")? {
        return Ok(ExitCode::SUCCESS);
    }
    graph.send_feedback(&waiting.agreed)?;
    done("Shared. The other teams see it after their next sync.");
    Ok(ExitCode::SUCCESS)
}

fn show(impact: &Impact) {
    match ui::stdout() {
        Some(console) => console.print(&ui::impact(impact)),
        None => {
            for fact in &impact.facts {
                let t = &fact.target;
                for team in &fact.teams {
                    let rated = |who: &str, v: Votes| if votes(v).is_empty() { String::new() } else { format!("  {who}: helped {}", votes(v)) };
                    println!(
                        "{} {}  {}  given {} times{}{}  {}",
                        ui::safe(&t.subject),
                        ui::safe(teialo_workspace::compact::predicate(&t.predicate)),
                        ui::safe(&team.team),
                        team.returned,
                        rated("agents", team.agents),
                        rated("people", team.people),
                        ui::safe(&ui::standing(team))
                    );
                }
            }
        }
    }
}

/// `teialo impact`: what the other teams made of this team's facts.
pub fn impact(graph: &Graph) -> Result<ExitCode> {
    let impact = graph.impact(true)?;
    if impact.facts.is_empty() {
        done("No other team has said anything about your facts yet.");
    } else {
        show(&impact);
        note("Given to an agent does not mean used in its answer, and helped does not mean correct.");
    }
    if !impact.settled.is_empty() {
        note(&format!("Changed since they were challenged: {}.", ui::some(&impact.settled, 8)));
    }
    let open = impact.facts.iter().filter(|f| f.open()).count();
    if open > 0 {
        ui::warning(&format!(
            "{} waits for your answer. Correct it and publish again, or `teialo feedback keep <thing> <says> \"why\"`.",
            add::count(open, "challenged fact")
        ));
    }
    Ok(ExitCode::SUCCESS)
}
