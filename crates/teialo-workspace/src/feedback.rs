//! What the teams of one organisation say about each other's facts, as files.
//!
//! Beside the facts a team publishes ([`crate::sharing`]) it keeps one file,
//! `feedback.json`, which only that team writes. For each fact of another team
//! it says whether this team checked it or challenges it, how often agents were
//! given it, and how often it helped; for a fact of its own, why the team
//! keeps it after a challenge.
//!
//! A fact is named by its team, its source and [`Claim::id`], which is made from
//! what the fact says. So what is said of a fact is never said of a later one: a
//! changed fact has not been checked, and is not challenged.
//!
//! What never goes in: a question, an answer, or a person. Counts wait on this
//! machine in `.teialo/feedback.log` until someone here shares them. A sync
//! copies every team's file to `.teialo/feedback.json`, which is what answers
//! read, so no answer waits for the shared folder.
//!
//! Helpful is not correct: no count or rating changes a fact's authority, its
//! place in an answer, or whether it is checked.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use teialo_core::canonical::Instant;
use teialo_core::digest::hex_sha256;
use teialo_core::{Claim, ClaimId, Record, Value, vocab};
use teialo_store::Store;

use crate::compact;
use crate::sharing::{Team, check_name, is_borrowed, listed, shared_folder};
use crate::workspace::{Result, Workspace, WorkspaceError};

/// The version of the file format this build writes and reads.
pub const FORMAT: u32 = 1;
/// The file each team keeps in its own part of the shared folder.
pub const FILE: &str = "feedback.json";
/// Longest reason for a challenge, or for keeping a fact.
pub const MAX_REASON: usize = 300;
/// Held while the team's file is changed. It stays, empty: taking it away could
/// let two people in at once.
const LOCK: &str = ".feedback.lock";
const HELD: &str = "feedback.json";
const LOG: &str = "feedback.log";
/// Past this the machine stops counting until the counts are shared.
const MAX_LOG: u64 = 16 * 1024 * 1024;
/// Days kept apart; earlier ones become one total.
const DAYS: usize = 90;

fn error(message: impl Into<String>) -> WorkspaceError {
    WorkspaceError::Config(message.into())
}

/// A fact, as every team can name it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Fact {
    /// `team/source`, also for the team's own.
    pub source: String,
    pub claim: ClaimId,
}

/// Why a fact is challenged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    Wrong,
    OutOfDate,
}

impl Problem {
    pub fn words(self) -> &'static str {
        match self {
            Self::Wrong => "wrong",
            Self::OutOfDate => "out of date",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Challenge {
    pub problem: Problem,
    pub reason: String,
    /// The day.
    pub on: String,
}

/// The publisher looked at a challenge and keeps the fact as it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    /// What it answers: another challenge needs another answer.
    pub challenge: Challenge,
    pub reason: String,
    pub on: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Votes {
    #[serde(default)]
    pub helped: u64,
    #[serde(default)]
    pub did_not_help: u64,
}

impl Votes {
    fn none(&self) -> bool {
        *self == Self::default()
    }

    fn add(&mut self, other: Self) {
        self.helped = self.helped.saturating_add(other.helped);
        self.did_not_help = self.did_not_help.saturating_add(other.did_not_help);
    }
}

fn zero(n: &u64) -> bool {
    *n == 0
}

/// All that one team says about one fact.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Said {
    /// What the fact is about, for people who read the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predicate: Option<String>,
    /// The day the team checked it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge: Option<Challenge>,
    /// Of the team's own fact: its answer to each team that challenged it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kept: BTreeMap<String, Kept>,
    /// How often agents were given it, by day. It does not say they used it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub returned: BTreeMap<String, u64>,
    /// The same, for the days before those.
    #[serde(default, skip_serializing_if = "zero")]
    pub returned_earlier: u64,
    #[serde(default, skip_serializing_if = "Votes::none")]
    pub agents: Votes,
    #[serde(default, skip_serializing_if = "Votes::none")]
    pub people: Votes,
}

impl Said {
    pub fn returned(&self) -> u64 {
        self.returned.values().fold(self.returned_earlier, |sum, n| sum.saturating_add(*n))
    }

    fn add_counts(&mut self, other: &Said) {
        for (day, n) in &other.returned {
            let count = self.returned.entry(day.clone()).or_default();
            *count = count.saturating_add(*n);
        }
        self.returned_earlier = self.returned_earlier.saturating_add(other.returned_earlier);
        while self.returned.len() > DAYS {
            let (_, n) = self.returned.pop_first().expect("more than none");
            self.returned_earlier = self.returned_earlier.saturating_add(n);
        }
        self.agents.add(other.agents);
        self.people.add(other.people);
    }
}

/// By source, then by claim.
pub type Facts = BTreeMap<String, BTreeMap<ClaimId, Said>>;

/// One team's file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feedback {
    /// Always `feedback`.
    teialo: String,
    pub format: u32,
    pub team: String,
    pub team_id: String,
    pub published_at: String,
    pub facts: Facts,
    /// Of the file with this left empty, so that damage is noticed.
    sha256: String,
}

impl Feedback {
    fn new(team: &Team) -> Self {
        Self {
            teialo: "feedback".into(),
            format: FORMAT,
            team: team.name.clone(),
            team_id: team.id.clone(),
            published_at: String::new(),
            facts: Facts::new(),
            sha256: String::new(),
        }
    }

    fn hash(&self) -> Result<String> {
        let open = Self { sha256: String::new(), ..self.clone() };
        Ok(hex_sha256(serde_json::to_string(&open).map_err(|e| error(e.to_string()))?.as_bytes()))
    }

    /// The file of the team whose folder it is in.
    fn read(path: &Path, team_id: &str) -> std::result::Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Self::parse(&text, team_id).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn parse(text: &str, team_id: &str) -> std::result::Result<Self, String> {
        let start: serde_json::Value = serde_json::from_str(text).map_err(|_| "it is damaged, or not a file of feedback")?;
        if start.get("teialo").and_then(|v| v.as_str()) != Some("feedback") {
            return Err("it is not a file of feedback".into());
        }
        if start.get("format").and_then(|v| v.as_u64()) != Some(FORMAT.into()) {
            return Err(format!("it has format {}, and this Teialo reads format {FORMAT}", start.get("format").unwrap_or_default()));
        }
        let file: Self = serde_json::from_value(start).map_err(|e| e.to_string())?;
        if file.hash().map_err(|e| e.to_string())? != file.sha256 {
            return Err("it is damaged: it was changed after it was published".into());
        }
        check_name(&file.team)?;
        if file.team_id != team_id {
            return Err(format!("it says it is from `{}`, whose folder this is not", file.team_id));
        }
        for said in file.facts.values().flat_map(BTreeMap::values) {
            for challenge in said.challenge.iter().chain(said.kept.values().map(|k| &k.challenge)) {
                check_reason(&challenge.reason)?;
                check_day(&challenge.on)?;
            }
            for kept in said.kept.values() {
                check_reason(&kept.reason)?;
                check_day(&kept.on)?;
            }
            said.checked.iter().chain(said.returned.keys()).try_for_each(|day| check_day(day))?;
        }
        Ok(file)
    }

    fn write(&mut self, path: &Path, now: String) -> Result<()> {
        self.published_at = now;
        self.sha256 = self.hash()?;
        let text = serde_json::to_string_pretty(self).map_err(|e| error(e.to_string()))? + "\n";
        std::fs::create_dir_all(path.parent().expect("a file in a folder"))?;
        Ok(replace(path, &text)?)
    }

    fn said(&mut self, target: &Target) -> &mut Said {
        let said = self.facts.entry(target.fact.source.clone()).or_default().entry(target.fact.claim.clone()).or_default();
        said.subject = Some(target.subject.clone());
        said.predicate = Some(target.predicate.clone());
        said
    }
}

/// A reader sees the old file or the new one, never half of one.
fn replace(path: &Path, text: &str) -> std::io::Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let partial = path.with_file_name(format!(".{name}.{}.partial", std::process::id()));
    let written = std::fs::write(&partial, text).and_then(|()| std::fs::rename(&partial, path));
    if written.is_err() {
        _ = std::fs::remove_file(&partial);
    }
    written
}

fn check_reason(reason: &str) -> std::result::Result<(), String> {
    let good = !reason.trim().is_empty() && reason.chars().count() <= MAX_REASON && !reason.chars().any(char::is_control);
    if good { Ok(()) } else { Err(format!("a reason is one line of at most {MAX_REASON} characters")) }
}

fn check_day(day: &str) -> std::result::Result<(), String> {
    if day.len() == 10 && Instant::parse(day).is_some() { Ok(()) } else { Err(format!("`{day}` is not a day")) }
}

/// Where this machine keeps its part. A hosted graph touches no file.
fn state(workspace: &Workspace) -> Result<PathBuf> {
    if workspace.root.as_os_str().is_empty() {
        Err(error("a hosted graph keeps no feedback: it has no workspace directory"))
    } else {
        Ok(workspace.state_dir())
    }
}

fn today(workspace: &Workspace) -> String {
    workspace.now().get(..10).unwrap_or_default().to_string()
}

/// `2026-01-01` is 30 days before `2026-01-31`.
fn days_before(day: &str, days: i64) -> String {
    Instant::parse(day).map(|d| d.minus_days(days).to_string().chars().take(10).collect()).unwrap_or_default()
}

// ---- What answers show ----

#[derive(Clone, Debug)]
struct Objection {
    team: String,
    challenge: Challenge,
    kept: Option<(String, Kept)>,
}

#[derive(Clone, Debug, Default)]
struct Mark {
    checked: Vec<String>,
    objections: Vec<Objection>,
}

/// What the teams say of the facts here, ready to show beside them.
#[derive(Debug, Default)]
pub struct Marks {
    own: Option<String>,
    marks: HashMap<Fact, Mark>,
    /// Whether this team counts which borrowed facts agents are given.
    counting: bool,
}

/// What a held copy was when it was read.
pub(crate) type Stamp = Option<(SystemTime, u64)>;

pub(crate) fn stamp(workspace: &Workspace) -> Stamp {
    let about = std::fs::metadata(state(workspace).ok()?.join(HELD)).ok()?;
    Some((about.modified().ok()?, about.len()))
}

/// The name of `source` among the teams: `None` while this team has no name.
fn shared_name(own: Option<&str>, source: &str) -> Option<String> {
    if is_borrowed(source) { Some(source.to_string()) } else { own.map(|team| format!("{team}/{source}")) }
}

/// The team a source is of.
fn team_of(source: &str) -> &str {
    source.split('/').next().unwrap_or_default()
}

impl Marks {
    pub(crate) fn load(workspace: &Workspace) -> Self {
        let held = held(workspace);
        let own = Team::of(workspace).ok().map(|t| t.id);
        let mut marks: HashMap<Fact, Mark> = HashMap::new();
        for file in &held {
            for (source, facts) in &file.facts {
                // No team checks or challenges its own.
                if team_of(source) == file.team_id {
                    continue;
                }
                for (claim, said) in facts.iter().filter(|(_, s)| s.checked.is_some() || s.challenge.is_some()) {
                    let mark = marks.entry(Fact { source: source.clone(), claim: claim.clone() }).or_default();
                    if said.checked.is_some() {
                        mark.checked.push(file.team.clone());
                    }
                    if let Some(challenge) = &said.challenge {
                        let kept = answer(&held, source, claim, &file.team_id, challenge);
                        mark.objections.push(Objection { team: file.team.clone(), challenge: challenge.clone(), kept });
                    }
                }
            }
        }
        Self { own, marks, counting: workspace.config.team.usage }
    }

    /// The names a value has among the teams, one for each source.
    fn facts(&self, subject: &str, predicate: &str, value: &Value) -> Vec<Fact> {
        let claim = Claim {
            subject: subject.into(),
            predicate: predicate.into(),
            object: value.object.clone(),
            qualifiers: value.qualifiers.clone(),
            valid: value.valid.clone(),
        }
        .id();
        let mut sources: Vec<String> = value.sources.iter().filter_map(|p| shared_name(self.own.as_deref(), &p.source_id)).collect();
        sources.dedup();
        sources.into_iter().map(|source| Fact { source, claim: claim.clone() }).collect()
    }

    /// ` ✓ checked by Finance`, ` ⚠ CHALLENGED by Finance as out of date: "…"`, or nothing.
    pub fn text(&self, subject: &str, predicate: &str, value: &Value) -> String {
        if self.marks.is_empty() {
            return String::new();
        }
        let (mut checked, mut out) = (BTreeSet::new(), String::new());
        for mark in self.facts(subject, predicate, value).iter().filter_map(|f| self.marks.get(f)) {
            checked.extend(mark.checked.iter().map(String::as_str));
            for Objection { team, challenge, kept } in &mark.objections {
                let quote = |text: &str| format!("\"{text}\"{}", compact::instruction_marker(text));
                out += &format!(" ⚠ CHALLENGED by {team} as {}: {}", challenge.problem.words(), quote(&challenge.reason));
                if let Some((publisher, kept)) = kept {
                    out += &format!("; {publisher} keeps it: {}", quote(&kept.reason));
                }
            }
        }
        if !checked.is_empty() {
            out.insert_str(0, &format!(" ✓ checked by {}", checked.into_iter().collect::<Vec<_>>().join(", ")));
        }
        out
    }

    /// Whether there may be something to show or count for facts of these sources.
    pub(crate) fn needed(&self, sources: &[teialo_core::Provenance]) -> bool {
        !self.marks.is_empty() || (self.counting && sources.iter().any(|p| is_borrowed(&p.source_id)))
    }

    /// Whether anything said of `view` is challenged.
    pub fn challenged(&self, view: &teialo_core::EntityView) -> bool {
        !self.marks.is_empty()
            && view.properties.iter().any(|p| {
                let values = p.conflict.as_ref().map_or(&p.values, |c| &c.candidates);
                values.iter().any(|v| self.facts(&view.id, &p.predicate, v).iter().any(|f| self.marks.get(f).is_some_and(|m| !m.objections.is_empty())))
            })
    }

    /// The borrowed facts in a value that an agent is given, if they are counted.
    pub fn borrowed(&self, subject: &str, predicate: &str, value: &Value) -> Vec<Fact> {
        if !self.counting || !value.sources.iter().any(|p| is_borrowed(&p.source_id)) {
            return Vec::new();
        }
        let mut facts = self.facts(subject, predicate, value);
        facts.retain(|f| Some(team_of(&f.source)) != self.own.as_deref());
        facts
    }
}

/// The publisher's answer to a challenge as it stands.
fn answer(held: &[Feedback], source: &str, claim: &str, from: &str, challenge: &Challenge) -> Option<(String, Kept)> {
    let publisher = held.iter().find(|f| f.team_id == team_of(source))?;
    let kept = publisher.facts.get(source)?.get(claim)?.kept.get(from)?;
    (kept.challenge == *challenge).then(|| (publisher.team.clone(), kept.clone()))
}

// ---- The held copy ----

fn held(workspace: &Workspace) -> Vec<Feedback> {
    // Copies can always be made again, so one that cannot be read is none.
    state(workspace).ok().and_then(|dir| std::fs::read_to_string(dir.join(HELD)).ok()).and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// The held copy, with only what is said of facts that `exists` knows by the id
/// of their source here, and how many others were said something of.
pub(crate) fn about(workspace: &Workspace, exists: impl Fn(&str, &str) -> bool) -> (Vec<Feedback>, usize) {
    let own = Team::of(workspace).ok().map(|t| format!("{}/", t.id));
    let mut files = held(workspace);
    let mut dropped = BTreeSet::new();
    for file in &mut files {
        for (source, facts) in &mut file.facts {
            let here = own.as_ref().and_then(|own| source.strip_prefix(own.as_str())).unwrap_or(source);
            facts.retain(|claim, _| {
                let known = exists(here, claim);
                if !known {
                    dropped.insert((source.clone(), claim.clone()));
                }
                known
            });
        }
        file.facts.retain(|_, facts| !facts.is_empty());
        file.sha256 = file.hash().unwrap_or_default();
    }
    (files, dropped.len())
}

/// Hold `files` in the workspace at `root`, as a sync would.
#[cfg(feature = "sqlite")]
pub(crate) fn hold(root: &Path, files: &[Feedback]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let dir = root.join(crate::workspace::STATE_DIR);
    std::fs::create_dir_all(&dir)?;
    Ok(replace(&dir.join(HELD), &serde_json::to_string(files).map_err(|e| error(e.to_string()))?)?)
}

/// Copy every team's file here. A file that cannot be read leaves what was
/// held from that team, and is told.
pub(crate) fn gather(workspace: &Workspace) -> Result<Vec<String>> {
    let Some(folder) = shared_folder(workspace) else { return Ok(Vec::new()) };
    let before = held(workspace);
    let mut problems = Vec::new();
    let mut files = Vec::new();
    let teams = match std::fs::read_dir(&folder) {
        Ok(teams) => teams,
        Err(e) => return Ok(vec![format!("cannot read what the other teams say, in {}: {e}", folder.display())]),
    };
    for team in teams {
        let team = team?;
        let path = team.path().join(FILE);
        let Some(id) = team.file_name().to_str().map(str::to_string) else { continue };
        if !path.is_file() {
            continue;
        }
        match Feedback::read(&path, &id) {
            Ok(file) => files.push(file),
            Err(problem) => {
                problems.push(problem);
                files.extend(before.iter().find(|f| f.team_id == id).cloned());
            }
        }
    }
    files.sort_by(|a, b| a.team_id.cmp(&b.team_id));
    if files != before {
        std::fs::create_dir_all(state(workspace)?)?;
        replace(&state(workspace)?.join(HELD), &serde_json::to_string(&files).map_err(|e| error(e.to_string()))?)?;
    }
    Ok(problems)
}

// ---- Counting, on this machine ----

/// Who says whether a fact helped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    Agent,
    Person,
}

/// A line of the log: facts given in one answer, or rated.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    day: String,
    facts: BTreeMap<String, BTreeSet<ClaimId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rated: Option<Rated>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rated {
    by: By,
    helped: bool,
}

fn log(workspace: &Workspace) -> Result<File> {
    let dir = state(workspace)?;
    std::fs::create_dir_all(&dir)?;
    Ok(OpenOptions::new().read(true).append(true).create(true).open(dir.join(LOG))?)
}

fn append(workspace: &Workspace, facts: &[Fact], rated: Option<Rated>, wait: bool) -> Result<()> {
    if facts.is_empty() {
        return Ok(());
    }
    let mut line = Line { day: today(workspace), facts: BTreeMap::new(), rated };
    for Fact { source, claim } in facts {
        line.facts.entry(source.clone()).or_default().insert(claim.clone());
    }
    let mut text = serde_json::to_string(&line).map_err(|e| error(e.to_string()))?;
    text.push('\n');
    let mut log = log(workspace)?;
    // Held alone only while counts are being shared. An answer does not wait for that.
    if wait {
        log.lock_shared()?;
    } else {
        log.try_lock_shared().map_err(|e| error(e.to_string()))?;
    }
    if log.metadata()?.len() > MAX_LOG {
        return Err(error("too much feedback waits here to be shared: `teialo feedback send` shares it"));
    }
    // One write, so lines from several agents do not mix.
    Ok(log.write_all(text.as_bytes())?)
}

/// Count the borrowed facts an agent was given in one answer.
pub(crate) fn count(workspace: &Workspace, facts: &[Fact]) -> Result<()> {
    if workspace.config.team.usage { append(workspace, facts, None, false) } else { Ok(()) }
}

pub(crate) fn rate(workspace: &Workspace, facts: &[Fact], by: By, helped: bool) -> Result<()> {
    if let Some(fact) = facts.iter().find(|f| !is_borrowed(&f.source) || workspace.source_config(&f.source).is_none()) {
        return Err(error(format!("`{}` is not borrowed here: only another team's fact can be rated", fact.source)));
    }
    append(workspace, facts, Some(Rated { by, helped }), true)
}

/// Counts and ratings on this machine that are not shared yet.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Waiting {
    pub facts: Facts,
    /// Names exactly these, so that what a person agreed to is what is shared.
    pub agreed: String,
}

impl Waiting {
    pub fn is_empty(&self) -> bool {
        self.facts.is_empty()
    }

    fn read(text: &str) -> Self {
        let mut facts = Facts::new();
        // A line that was cut short is not counted.
        for line in text.lines().filter_map(|l| serde_json::from_str::<Line>(l).ok()) {
            let mut said = Said::default();
            match line.rated {
                None => _ = said.returned.insert(line.day, 1),
                Some(Rated { by, helped }) => {
                    let votes = Votes { helped: helped.into(), did_not_help: (!helped).into() };
                    match by {
                        By::Agent => said.agents = votes,
                        By::Person => said.people = votes,
                    }
                }
            }
            for (source, claims) in line.facts {
                let of = facts.entry(source).or_default();
                claims.into_iter().for_each(|claim| of.entry(claim).or_default().add_counts(&said));
            }
        }
        Self { facts, agreed: format!("{}:{}", text.len(), hex_sha256(text.as_bytes())) }
    }
}

pub(crate) fn waiting(workspace: &Workspace) -> Result<Waiting> {
    match std::fs::read_to_string(state(workspace)?.join(LOG)) {
        Ok(text) => Ok(Waiting::read(&text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Waiting::read("")),
        Err(e) => Err(e.into()),
    }
}

/// Add the counts a person was shown to the team's file, and take them out of
/// the log. What was counted since stays there.
pub(crate) fn send(workspace: &Workspace, store: &dyn Store, agreed: &str) -> Result<()> {
    let changed = || error("What waits here changed since you looked. Look again.");
    let mut log = log(workspace)?;
    log.lock()?;
    let mut text = String::new();
    log.read_to_string(&mut text)?;
    let length: usize = agreed.split(':').next().and_then(|n| n.parse().ok()).ok_or_else(changed)?;
    let (shown, since) = text.split_at_checked(length).ok_or_else(changed)?;
    let shown = Waiting::read(shown);
    if shown.agreed != agreed {
        return Err(changed());
    }
    let names = named(store)?;
    edit(workspace, |file| {
        for (source, facts) in &shown.facts {
            for (claim, counts) in facts {
                let said = file.facts.entry(source.clone()).or_default().entry(claim.clone()).or_default();
                said.add_counts(counts);
                if let Some((subject, predicate)) = names.get(&Fact { source: source.clone(), claim: claim.clone() }) {
                    said.subject = Some(subject.clone());
                    said.predicate = Some(predicate.clone());
                }
            }
        }
        Ok(())
    })?;
    log.set_len(0)?;
    log.seek(SeekFrom::Start(0))?;
    Ok(log.write_all(since.as_bytes())?)
}

// ---- What a team says ----

/// Change this team's file, and read them all again.
fn edit(workspace: &Workspace, change: impl FnOnce(&mut Feedback) -> Result<()>) -> Result<()> {
    let team = Team::of(workspace)?;
    let path = own_file(workspace, &team)?;
    // Someone else in the team may be sharing too: one after the other, so that
    // neither writes over what the other added. Let go when this returns.
    let _lock = lock(&path)?;
    let mut file = match path.exists() {
        true => Feedback::read(&path, &team.id).map_err(|e| error(format!("your team's feedback cannot be added to: {e}. Put it back as it was first")))?,
        false => Feedback::new(&team),
    };
    file.team = team.name;
    change(&mut file)?;
    file.facts.values_mut().for_each(|facts| facts.retain(|_, s| Said { subject: None, predicate: None, ..s.clone() } != Said::default()));
    file.facts.retain(|_, facts| !facts.is_empty());
    file.write(&path, workspace.now())?;
    gather(workspace).map(|_| ())
}

fn lock(path: &Path) -> Result<File> {
    let folder = path.parent().expect("a file in a folder");
    std::fs::create_dir_all(folder)?;
    let lock = OpenOptions::new().append(true).create(true).open(folder.join(LOCK))?;
    match lock.lock() {
        // Some network folders have no locks. Sharing still works there, one person at a time.
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {}
        locked => locked?,
    }
    Ok(lock)
}

fn own_file(workspace: &Workspace, team: &Team) -> Result<PathBuf> {
    let folder = shared_folder(workspace)
        .ok_or_else(|| error(format!("where do the teams share files? Add `shared = \"…\"` to [team] in {}", crate::config::CONFIG_FILE)))?;
    if !folder.is_dir() {
        return Err(error(format!("cannot find the shared folder {}", folder.display())));
    }
    Ok(folder.join(&team.id).join(FILE))
}

/// A fact in the store that a person can say something about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Target {
    #[serde(flatten)]
    pub fact: Fact,
    pub subject: String,
    /// What the thing is called.
    pub label: String,
    pub predicate: String,
    pub value: String,
}

/// What a person says about a fact.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// This team looked, and the other team's fact holds.
    Checked,
    /// This team says the other team's fact does not hold.
    Challenged { problem: Problem, reason: String },
    /// This team looked at the challenges to its own fact, and it holds.
    Kept { reason: String },
    /// Take back what this team said.
    Withdrawn,
}

/// The facts of other teams, or this team's own, about `thing`: its id or its
/// name. `says` is a predicate, by id or name.
pub(crate) fn find(workspace: &Workspace, store: &dyn Store, thing: &str, says: Option<&str>, own: bool) -> Result<Vec<Target>> {
    let team = Team::of(workspace)?;
    let labels = labels(store)?;
    let called = |id: &str, name: &str| {
        id == name || labels.get(id).is_some_and(|l| l.to_lowercase() == name.to_lowercase()) || compact::predicate(id).to_lowercase() == name.to_lowercase()
    };
    let mut out: Vec<Target> = records(store, own)?
        .filter(|r| called(&r.claim.subject, thing) && says.is_none_or(|s| called(&r.claim.predicate, s)))
        .filter_map(|r| target(&team, &labels, &r))
        .collect();
    out.sort_by(|a, b| (&a.subject, &a.predicate, &a.fact).cmp(&(&b.subject, &b.predicate, &b.fact)));
    out.dedup();
    Ok(out)
}

fn target(team: &Team, labels: &HashMap<String, String>, record: &Record) -> Option<Target> {
    let source = shared_name(Some(&team.id), &record.provenance.source_id)?;
    // A team's own facts, borrowed back from a file, are still its own.
    if is_borrowed(&record.provenance.source_id) && team_of(&source) == team.id {
        return None;
    }
    let Claim { subject, predicate, object, .. } = &record.claim;
    let text = compact::object(object);
    Some(Target {
        fact: Fact { source, claim: record.claim.id() },
        subject: subject.clone(),
        label: labels.get(subject).cloned().unwrap_or_else(|| subject.clone()),
        predicate: predicate.clone(),
        value: object.entity().and_then(|id| labels.get(id)).cloned().unwrap_or(text),
    })
}

/// The facts of this team, or those of the others.
fn records(store: &dyn Store, own: bool) -> Result<impl Iterator<Item = Record>> {
    let mut out = Vec::new();
    for subject in store.subjects()? {
        out.extend(
            store
                .records_about(&subject)?
                .into_iter()
                .filter(|r| r.provenance.authority != teialo_core::Authority::Proposed && is_borrowed(&r.provenance.source_id) != own),
        );
    }
    Ok(out.into_iter())
}

fn labels(store: &dyn Store) -> Result<HashMap<String, String>> {
    let labels = store.records_with_predicate(vocab::LABEL)?;
    Ok(labels.into_iter().rev().filter_map(|r| Some((r.claim.subject, r.claim.object.as_text()?.to_string()))).collect())
}

/// What each borrowed fact is about.
fn named(store: &dyn Store) -> Result<HashMap<Fact, (String, String)>> {
    let fact = |r: Record| (Fact { claim: r.claim.id(), source: r.provenance.source_id }, (r.claim.subject, r.claim.predicate));
    Ok(records(store, false)?.map(fact).collect())
}

/// Say it in this team's file, where the other teams see it.
pub(crate) fn judge(workspace: &Workspace, store: &dyn Store, fact: &Fact, verdict: &Verdict) -> Result<Target> {
    let team = Team::of(workspace)?;
    let own = team_of(&fact.source) == team.id;
    match (own, verdict) {
        (true, Verdict::Checked | Verdict::Challenged { .. }) => {
            return Err(error("this is your own team's fact: only another team can check or challenge it. If it is wrong, correct it and publish again"));
        }
        (false, Verdict::Kept { .. }) => return Err(error(format!("only {} can answer for this fact", team_of(&fact.source)))),
        _ => {}
    }
    if let Verdict::Challenged { reason, .. } | Verdict::Kept { reason } = verdict {
        check_reason(reason.trim()).map_err(error)?;
    }
    let labels = labels(store)?;
    let target = records(store, own)?
        .filter_map(|r| target(&team, &labels, &r))
        .find(|t| t.fact == *fact)
        .ok_or_else(|| error("this fact is not here any more: it may have changed. Look again"))?;
    let on = today(workspace);
    // What the others say now, not at the last sync.
    gather(workspace)?;
    let held = held(workspace);
    edit(workspace, |file| {
        let said = file.said(&target);
        match verdict {
            Verdict::Checked => (said.checked, said.challenge) = (Some(on), None),
            Verdict::Challenged { problem, reason } => {
                said.checked = None;
                said.challenge = Some(Challenge { problem: *problem, reason: reason.trim().into(), on });
            }
            Verdict::Withdrawn => (said.checked, said.challenge, said.kept) = (None, None, BTreeMap::new()),
            Verdict::Kept { reason } => {
                let challenges = held.iter().filter(|f| f.team_id != team.id);
                let open: Vec<_> =
                    challenges.filter_map(|f| Some((f.team_id.clone(), f.facts.get(&fact.source)?.get(&fact.claim)?.challenge.clone()?))).collect();
                if open.is_empty() {
                    return Err(error("no team challenges this fact now"));
                }
                said.kept = open.into_iter().map(|(from, challenge)| (from, Kept { challenge, reason: reason.trim().into(), on: on.clone() })).collect();
            }
        }
        Ok(())
    })?;
    Ok(target)
}

// ---- What a team sees ----

/// The names of a value among the teams, one for each source that has one.
pub fn names(workspace: &Workspace, subject: &str, predicate: &str, value: &Value) -> Vec<Fact> {
    let own = Team::of(workspace).ok().map(|t| t.id);
    Marks { own, ..Marks::default() }.facts(subject, predicate, value)
}

/// What one team says of a fact.
#[derive(Clone, Debug, Serialize)]
pub struct Opinion {
    pub team: String,
    pub checked: Option<String>,
    pub challenge: Option<Challenge>,
    /// The publisher's answer to that challenge.
    pub kept: Option<Kept>,
    /// How often its agents were given the fact, and in the last 30 days.
    pub returned: u64,
    pub lately: u64,
    pub agents: Votes,
    pub people: Votes,
}

/// A fact, and what the teams say of it.
#[derive(Clone, Debug, Serialize)]
pub struct Reviewed {
    #[serde(flatten)]
    pub target: Target,
    pub teams: Vec<Opinion>,
}

impl Reviewed {
    /// Challenged, and the publisher has not answered.
    pub fn open(&self) -> bool {
        self.teams.iter().any(|t| t.challenge.is_some() && t.kept.is_none())
    }

    pub fn returned(&self) -> u64 {
        self.teams.iter().fold(0, |sum, t| sum.saturating_add(t.returned))
    }
}

/// What the other teams made of this team's facts, or what is said of theirs.
#[derive(Clone, Debug, Serialize)]
pub struct Impact {
    /// Those that wait for an answer first, then the most returned.
    pub facts: Vec<Reviewed>,
    /// Challenged facts that have changed since, or gone: `concept:buyer definition`.
    pub settled: Vec<String>,
}

pub(crate) fn impact(workspace: &Workspace, store: &dyn Store, own: bool) -> Result<Impact> {
    let team = Team::of(workspace)?;
    let held = held(workspace);
    let labels = labels(store)?;
    let from = days_before(&today(workspace), 30);
    let mut seen: BTreeMap<Fact, Vec<Opinion>> = BTreeMap::new();
    let mut about: BTreeMap<Fact, String> = BTreeMap::new();
    for file in &held {
        for (source, facts) in facts_of(file, &team, own) {
            for (claim, said) in facts {
                let fact = Fact { source: source.clone(), claim: claim.clone() };
                let kept = said.challenge.as_ref().and_then(|c| answer(&held, source, claim, &file.team_id, c)).map(|(_, kept)| kept);
                if said.challenge.is_some()
                    && let (Some(subject), Some(predicate)) = (&said.subject, &said.predicate)
                {
                    about.insert(fact.clone(), format!("{subject} {}", compact::predicate(predicate)));
                }
                seen.entry(fact).or_default().push(Opinion {
                    team: file.team.clone(),
                    checked: said.checked.clone(),
                    challenge: said.challenge.clone(),
                    kept,
                    returned: said.returned(),
                    lately: said.returned.range(from.clone()..).fold(0, |sum, (_, n)| sum.saturating_add(*n)),
                    agents: said.agents,
                    people: said.people,
                });
            }
        }
    }
    let mut facts = Vec::new();
    // Nothing said, nothing to look for.
    let records = if seen.is_empty() { None } else { Some(records(store, own)?) };
    for record in records.into_iter().flatten() {
        let Some(target) = target(&team, &labels, &record) else { continue };
        if let Some(teams) = seen.remove(&target.fact) {
            about.remove(&target.fact);
            facts.push(Reviewed { target, teams });
        }
    }
    facts.sort_by(|a, b| {
        (b.open(), b.returned())
            .cmp(&(a.open(), a.returned()))
            .then_with(|| (&a.target.subject, &a.target.predicate).cmp(&(&b.target.subject, &b.target.predicate)))
    });
    Ok(Impact { facts, settled: about.into_values().collect::<BTreeSet<_>>().into_iter().collect() })
}

/// What a file says of this team's facts, or of others'; never of its own.
fn facts_of<'a>(file: &'a Feedback, team: &'a Team, own: bool) -> impl Iterator<Item = (&'a String, &'a BTreeMap<ClaimId, Said>)> {
    file.facts.iter().filter(move |(source, _)| team_of(source) != file.team_id && (team_of(source) == team.id) == own)
}

/// `a, b and 3 more`: the teams that `facts` are from.
pub fn publishers(facts: &Facts) -> String {
    listed(&facts.keys().map(String::as_str).collect::<Vec<_>>(), 5)
}

/// Facts of the other teams an agent can rate, by thing and predicate.
pub(crate) fn rateable(workspace: &Workspace, store: &dyn Store, thing: &str, says: Option<&str>) -> Result<Vec<Fact>> {
    Ok(find(workspace, store, thing, says, false)?.into_iter().map(|t| t.fact).collect())
}

/// Whether there is anything here to give feedback on.
pub fn borrows(workspace: &Workspace) -> bool {
    !workspace.sources_with_role(crate::kinds::SourceRole::Borrowed).is_empty()
}
