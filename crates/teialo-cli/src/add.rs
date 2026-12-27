//! `teialo add`: facts in a person's own words, from the command line.
//!
//! The person who runs it is the author, so facts go to their pack. It asks
//! first; where nobody can answer, it writes only when told to with `--yes`.

use std::collections::BTreeSet;
use std::io::{BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use teialo_workspace::Graph;
use teialo_workspace::graph::{NewFact, PlannedFact};
use teialo_workspace::{add, compact};

use crate::{done, note, reviewer, ui};

#[derive(clap::Args)]
pub struct Args {
    /// What the fact is about: a name or an id, new or known.
    #[arg(required_unless_present = "file", requires = "says")]
    thing: Option<String>,
    /// What it says: `Applies to`, `definition`, `owned by`, or anything new.
    #[arg(requires = "value")]
    says: Option<String>,
    /// The value. The name of a known thing links to it where that fits.
    value: Option<String>,
    /// What kind of thing it is, for one that has no kind yet.
    #[arg(long, requires = "thing")]
    kind: Option<String>,
    /// Add every row of this file (`-` for standard input): thing, what it
    /// says, value and, if you like, kind. CSV, tab-separated, or `a | b | c`.
    #[arg(long, short, value_name = "FILE", conflicts_with = "thing")]
    file: Option<PathBuf>,
    /// How the file separates its columns, where its name and first row do not say.
    #[arg(long, value_enum, requires = "file")]
    format: Option<Format>,
    /// Your name, recorded with the facts (defaults to git user.name).
    #[arg(long)]
    by: Option<String>,
    /// Add without asking.
    #[arg(long, short, conflicts_with = "dry_run")]
    yes: bool,
    /// Only show what would change.
    #[arg(long)]
    dry_run: bool,
}

pub fn run(graph: &Graph, args: Args) -> Result<ExitCode> {
    // Names are looked up in what was synced; without it, all would seem new.
    let status = graph.status()?;
    if status.sources.is_empty() {
        bail!("nothing is synced yet, so names cannot be looked up; run `teialo sync` first");
    }
    let (rows, lines) = match &args.file {
        Some(path) => read(path, args.format)?,
        None => {
            let part = |p: &Option<String>| p.clone().unwrap_or_default();
            (vec![NewFact { thing: part(&args.thing), kind: args.kind.clone(), says: part(&args.says), value: part(&args.value) }], Vec::new())
        }
    };
    if rows.is_empty() {
        bail!("there are no facts in that file");
    }
    let plan = graph.plan_facts(&rows)?;
    if !plan.problems.is_empty() {
        for p in &plan.problems {
            let at = lines.get(p.row - 1).map(|line| format!("line {line} ")).unwrap_or_default();
            ui::message("bold red", "problem:", &format!("{at}{}", p.message));
        }
        bail!("nothing was added: {} to fix first", count(plan.problems.len(), "row"));
    }
    match ui::stdout() {
        Some(console) => ui::print(&console, vec![Box::new(ui::planned(&plan.facts))]),
        None => {
            for (fact, notes) in plan.facts.iter().zip(notes(&plan.facts)) {
                let notes: Vec<String> = notes.into_iter().map(|(_, note)| note).collect();
                let value = ui::safe(&compact::object(&fact.object)).replace('\n', " ");
                println!(
                    "{}  {}  {value}{}",
                    fact.thing,
                    compact::predicate(&fact.predicate),
                    if notes.is_empty() { String::new() } else { format!("  ({})", notes.join("; ")) }
                );
            }
        }
    }
    let new = plan.new_facts();
    if new == 0 {
        done("Your pack already says all of this; nothing to add.");
        return Ok(ExitCode::SUCCESS);
    }
    if args.dry_run {
        note(&format!("{} would be added. Nothing was written.", count(new, "fact")));
        return Ok(ExitCode::SUCCESS);
    }
    let by = reviewer(args.by)?;
    if !args.yes && !ask(&format!("Add {} as {by}?", count(new, "fact")), "added")? {
        return Ok(ExitCode::SUCCESS);
    }
    graph.add_facts(&rows, &by)?;
    let workspace = graph.workspace();
    let (_, dir) = workspace.proposal_target()?;
    let path = dir.strip_prefix(&workspace.root).unwrap_or(&dir).join(add::FILE);
    done(&format!("Added {} to {}. Review and commit it.", count(new, "fact"), path.display()));
    Ok(ExitCode::SUCCESS)
}

pub fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Whether the person says yes. If not, says that nothing was `done`.
pub fn ask(question: &str, done: &str) -> Result<bool> {
    // `--file -` has used standard input, so there is no answer to read.
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        bail!("nothing was {done}: nobody can be asked here. Check the list above, then pass --yes");
    }
    print!("{} [y/N] ", ui::safe(question));
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    let yes = ["y", "yes"].contains(&answer.trim().to_lowercase().as_str());
    if !yes {
        note(&format!("Nothing was {done}."));
    }
    Ok(yes)
}

/// What is worth knowing about each row before it is added, with a style each.
/// What several rows need is made once, so it is said once.
pub fn notes(facts: &[PlannedFact]) -> Vec<Vec<(&'static str, String)>> {
    let mut told = BTreeSet::new();
    facts.iter().map(|fact| row_notes(fact, &mut told)).collect()
}

fn row_notes<'a>(fact: &'a PlannedFact, told: &mut BTreeSet<&'a str>) -> Vec<(&'static str, String)> {
    if fact.already_said {
        return vec![("dim", "already recorded".into())];
    }
    let mut notes = Vec::new();
    if fact.new_thing && told.insert(&fact.thing) {
        notes.push(("green", format!("new {}", fact.kind_label.as_deref().unwrap_or("thing"))));
    }
    if fact.new_kind && fact.kind.as_ref().is_some_and(|kind| told.insert(kind)) {
        notes.push(("green", format!("new kind of thing: {}", fact.kind_label.as_deref().unwrap_or_default())));
    }
    if fact.new_predicate && told.insert(&fact.predicate) {
        notes.push(("green", format!("new kind of fact: {}", fact.predicate_label)));
    }
    if !fact.similar.is_empty() {
        let similar: Vec<&str> = fact.similar.iter().map(|s| s.id.as_str()).collect();
        notes.push(("yellow", format!("did you mean {}?", similar.join(" or "))));
    }
    if !fact.disagrees_with.is_empty() {
        notes.push(("yellow", format!("disagrees with {}; both are kept", fact.disagrees_with.join(", "))));
    }
    notes.into_iter().map(|(style, note)| (style, ui::safe(&note).replace('\n', " "))).collect()
}

/// How a file separates its columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
enum Format {
    /// `a,b,c`, with quotation marks around a value that has a comma.
    Csv,
    /// Separated by tabs, as copied from a spreadsheet.
    Tsv,
    /// `a | b | c`, written by hand.
    Pipe,
}

impl Format {
    fn separator(self) -> u8 {
        match self {
            Self::Csv => b',',
            Self::Tsv => b'\t',
            Self::Pipe => b'|',
        }
    }

    /// The only format in which the first row has the right columns. A guess
    /// between two could record something else than the person wrote.
    fn of(text: &str) -> Result<Self> {
        let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
        // Every second piece is inside quotation marks; what is left of it keeps its place.
        let unquoted = first.split('"').step_by(2).collect::<Vec<_>>().join("\"");
        let columns = |text: &str, format: Self| {
            let separator = char::from(format.separator());
            text.trim_end_matches([separator, ' ']).matches(separator).count() + 1
        };
        let fits = |format: &Self| match format {
            // Quotation marks do not hold a value together there.
            Self::Pipe => (3..=4).contains(&columns(first, *format)) && first.matches('|').count() == unquoted.matches('|').count(),
            _ => (3..=4).contains(&columns(&unquoted, *format)),
        };
        match [Self::Csv, Self::Tsv, Self::Pipe].into_iter().filter(fits).collect::<Vec<_>>()[..] {
            [format] => Ok(format),
            [] => bail!(
                "nothing was added: the first row needs a thing, what it says and a value, then its kind if you like. If it has them, pass --format csv, tsv or pipe"
            ),
            _ => bail!("nothing was added: the first row can be read in more than one way. Pass --format csv, tsv or pipe"),
        }
    }
}

/// The rows of a file, and the line each is on.
fn read(path: &Path, format: Option<Format>) -> Result<(Vec<NewFact>, Vec<u64>)> {
    let mut text = String::new();
    if path == Path::new("-") {
        std::io::stdin().read_to_string(&mut text).context("cannot read standard input")?;
    } else {
        text = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    }
    let named = |name: &str| path.extension().is_some_and(|e| e.eq_ignore_ascii_case(name));
    let by_name = if named("csv") { Some(Format::Csv) } else { named("tsv").then_some(Format::Tsv) };
    rows(&text, format.or(by_name))
}

fn rows(text: &str, format: Option<Format>) -> Result<(Vec<NewFact>, Vec<u64>)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let format = match format {
        Some(format) => format,
        None => Format::of(text)?,
    };
    let separator = format.separator();
    // In `a | b | c` a quotation mark is only that.
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(separator)
        .quoting(separator != b'|')
        .trim(csv::Trim::All)
        .from_reader(text.as_bytes());
    let (mut rows, mut lines, mut wrong) = (Vec::new(), Vec::new(), Vec::new());
    for (at, record) in reader.records().enumerate() {
        let record = record.context("that file cannot be read as rows")?;
        // The reader's position is before any blank lines it skipped.
        let line = record.position().map_or(0, |p| {
            let ahead = text.as_bytes().get(p.byte() as usize..).unwrap_or_default();
            p.line() + ahead.iter().take_while(|b| b.is_ascii_whitespace()).filter(|b| **b == b'\n').count() as u64
        });
        let mut cells: Vec<&str> = record.iter().collect();
        // Spreadsheets pad short rows, and leave blank ones.
        while cells.len() > 3 && cells.last().is_some_and(|c| c.is_empty()) {
            cells.pop();
        }
        if cells.iter().all(|c| c.is_empty()) {
            continue;
        }
        if at == 0 && cells[0].eq_ignore_ascii_case("thing") && cells.get(2).is_some_and(|c| c.eq_ignore_ascii_case("value")) {
            continue;
        }
        let Some((&[thing, says, value], rest)) = cells.split_first_chunk::<3>().filter(|(_, rest)| rest.len() <= 1) else {
            wrong.push(line);
            continue;
        };
        let kind = rest.first();
        rows.push(NewFact { thing: thing.into(), kind: kind.map(|k| k.to_string()), says: says.into(), value: value.into() });
        lines.push(line);
    }
    if !wrong.is_empty() {
        let at: Vec<String> = wrong.iter().take(10).map(u64::to_string).collect();
        let more = if wrong.len() > 10 { ", …" } else { "" };
        bail!("nothing was added: each row needs a thing, what it says and a value, then its kind if you like. Look at line {}{more}", at.join(", "));
    }
    Ok((rows, lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(text: &str, format: Option<Format>) -> Vec<(String, String, String, Option<String>, u64)> {
        let (rows, lines) = rows(text, format).unwrap();
        rows.into_iter().zip(lines).map(|(r, line)| (r.thing, r.says, r.value, r.kind, line)).collect()
    }

    #[test]
    fn a_file_can_come_from_a_spreadsheet_or_be_written_by_hand() {
        let row = |value: &str, kind: Option<&str>, line| ("Refunds".to_string(), "limit".to_string(), value.to_string(), kind.map(str::to_string), line);
        assert_eq!(
            cells("\u{feff}Thing,Says,Value,Kind\n\nRefunds,limit,\"30, or \"\"so\"\"\",Policy\nRefunds,limit,x,\n", Some(Format::Csv)),
            [row("30, or \"so\"", Some("Policy"), 3), row("x", None, 4)]
        );
        assert_eq!(cells("Refunds\tlimit\ta, b | c\n", None), [row("a, b | c", None, 1)]);
        assert_eq!(cells("Refunds | limit | 30 \"days\" | Policy\n\nRefunds|limit|x", None), [row("30 \"days\"", Some("Policy"), 1), row("x", None, 3)]);
    }

    #[test]
    fn a_separator_inside_a_value_does_not_split_it() {
        let value = |text: &str, format| cells(text, format)[0].2.clone();
        assert_eq!(value("Refunds,note,\"shop | app | phone\",Policy\n", None), "shop | app | phone");
        assert_eq!(value("Refunds,note,\"a\tb\tc\"\n", None), "a\tb\tc");
        assert_eq!(value("Refunds | note | 30 days, EU\n", None), "30 days, EU");
        // What could be either is asked, not guessed.
        for text in ["Refunds | note | EU, UK, US\n", "Refunds,note,a | b | c\n", "Refunds | note | \"a | b\"\n"] {
            assert!(rows(text, None).unwrap_err().to_string().contains("--format"), "{text}");
        }
        assert_eq!(value("Refunds | note | EU, UK, US\n", Some(Format::Pipe)), "EU, UK, US");
        assert_eq!(value("Refunds,note,a | b | c\n", Some(Format::Csv)), "a | b | c");
    }

    #[test]
    fn a_row_with_the_wrong_columns_is_named_by_its_line() {
        let error = rows("a,b,c\na,b\n\na,b,c,d,e\n", Some(Format::Csv)).unwrap_err().to_string();
        assert!(error.ends_with("Look at line 2, 4"), "{error}");
    }
}
