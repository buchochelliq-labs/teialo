//! Facts shared between the teams of one organisation, as files.
//!
//! A team publishes one of its sources as a file in a place the teams already
//! share. Another team adds the file as a source of `kind = "borrowed"`, whose
//! id names the team and its source: `analytics/repo`. No other source can have
//! a `/` in its id, so one team's facts are never taken for another's.
//!
//! ```text
//! {"teialo":"facts","format":1,"team":"Analytics","team_id":"analytics","source":"repo","version":2,…}
//! {"claim":{"subject":"concept:buyer","predicate":"onto:label","object":{"literal":"Buyer"}},"authority":"reviewed"}
//! {"sha256":"…"}
//! ```
//!
//! The last line is the hash of all those before it, so a file that was cut
//! short or changed is noticed. It does not prove who wrote the file: whoever
//! can write to the shared place can.
//!
//! What a borrowed file says of types and predicates (their cardinality,
//! behaviour and so on) would change how this team's own facts are read, so it
//! is left out until the team adopts it, by id, with `adopt`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use teialo_core::canonical::Instant;
use teialo_core::digest::hex_sha256;
use teialo_core::{Authority, Claim, Layer, Page, Provenance, Record, Source, SourceError, SourceInfo, vocab};
use teialo_store::Store;

use crate::behaviours::slug;
use crate::config::CONFIG_FILE;
use crate::kinds::{ConfiguredSource, SourceContext, SourceRole};
use crate::workspace::{Result, Workspace, WorkspaceError};

/// The `kind` of a source that reads another team's published file.
pub const KIND: &str = "borrowed";
/// The version of the file format this build writes and reads.
pub const FORMAT: u32 = 1;
/// Longest team name.
const MAX_NAME: usize = 80;

/// Whether a source is another team's: its id is `team/source`.
pub fn is_borrowed(source_id: &str) -> bool {
    source_id.contains('/')
}

/// How sure a source is, for people: another team's review is said to be theirs.
pub fn authority(p: &Provenance) -> String {
    let word = serde_json::to_value(p.authority).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    match &p.attributed_to {
        Some(team) if is_borrowed(&p.source_id) => format!("{word} by {team}"),
        _ => word,
    }
}

/// The first line of a published file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    /// Always `facts`.
    teialo: String,
    pub format: u32,
    /// The team's name, for people.
    pub team: String,
    pub team_id: String,
    /// The source's id in the team's own workspace.
    pub source: String,
    /// 1, then one more each time the facts change.
    pub version: u32,
    pub published_at: String,
    /// When the team last synced the source.
    pub synced_at: String,
    /// The hash of the version before this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
    pub facts: usize,
}

impl Header {
    /// The id of the source here: `analytics/repo`.
    pub fn id(&self) -> String {
        format!("{}/{}", self.team_id, self.source)
    }

    /// The day the facts are of.
    pub fn day(&self) -> &str {
        self.synced_at.get(..10).unwrap_or(&self.synced_at)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Trailer {
    sha256: String,
}

/// A fact as published: without the person who reviewed it, their reasons and
/// what it was derived from, which are the team's own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fact {
    claim: Claim,
    authority: Authority,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    locator: Option<String>,
}

/// A published file, read and checked.
#[derive(Clone, Debug)]
pub struct Published {
    pub header: Header,
    pub sha256: String,
    facts: Vec<Fact>,
}

impl Published {
    pub fn read(path: &Path) -> std::result::Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn parse(text: &str) -> std::result::Result<Self, String> {
        // Git may have changed the line endings; no line has one inside it.
        let lines: Vec<&str> = text.lines().collect();
        let [first, facts @ .., last] = &lines[..] else { return Err("it is not a file of published facts".into()) };
        let start: serde_json::Value = serde_json::from_str(first).unwrap_or_default();
        if start.get("teialo").and_then(|v| v.as_str()) != Some("facts") {
            return Err("it is not a file of published facts".into());
        }
        // Before the rest: a later format may have other fields.
        if start.get("format").and_then(|v| v.as_u64()) != Some(FORMAT.into()) {
            return Err(format!("it has format {}, and this Teialo reads format {FORMAT}", start.get("format").unwrap_or_default()));
        }
        const DAMAGED: &str = "it is damaged: it was cut short or changed after it was published";
        let trailer: Trailer = serde_json::from_str(last).map_err(|_| DAMAGED)?;
        if trailer.sha256 != hash(&lines[..lines.len() - 1]) {
            return Err(DAMAGED.into());
        }
        let header: Header = serde_json::from_str(first).map_err(|e| format!("line 1: {e}"))?;
        check_id(&header.team_id)?;
        check_id(&header.source)?;
        check_name(&header.team)?;
        if [&header.published_at, &header.synced_at].into_iter().any(|t| Instant::parse(t).is_none()) {
            return Err("line 1: a date cannot be read".into());
        }
        let facts = facts.iter().enumerate().map(|(i, line)| {
            let fact: Fact = serde_json::from_str(line).map_err(|e| format!("line {}: {e}", i + 2))?;
            if fact.authority == Authority::Proposed {
                return Err(format!("line {}: a proposal is not a fact", i + 2));
            }
            Ok(fact)
        });
        Ok(Self { facts: facts.collect::<std::result::Result<_, String>>()?, sha256: trailer.sha256, header })
    }

    fn page(&self, info: &SourceInfo, adopt: &[String]) -> Page {
        let (records, notes) = self.records(&info.id, info.layer, adopt);
        Page { records, version: Some(self.version()), notes, ..Page::default() }
    }

    /// The version as a source has it: `v2 of 2026-01-31 sha256:…`.
    pub fn version(&self) -> String {
        format!("v{} of {} sha256:{}", self.header.version, self.header.day(), self.sha256)
    }

    /// Whether this can replace the version a workspace holds. One that is
    /// older, or that does not follow from it, cannot.
    fn follows(&self, held: &str) -> std::result::Result<(), String> {
        let Some((version, sha256)) = held_version(held).zip(held.split_once(" sha256:").map(|(_, hash)| hash)) else { return Ok(()) };
        let Header { team, version: new, previous, .. } = &self.header;
        let problem = if sha256 == self.sha256 {
            return Ok(());
        } else if *new < version {
            format!("it is version {new}, older than version {version}, which you have")
        } else if *new == version {
            format!("it is another version {version} than the one you have")
        } else if *new == version + 1 && previous.as_deref() != Some(sha256) {
            format!("it does not follow from version {version}, which you have")
        } else {
            return Ok(());
        };
        Err(format!("{problem}. Ask {team}. If they started again on purpose, take the source out of {CONFIG_FILE}, sync, and borrow it again"))
    }

    /// The ids of the types and predicates it sets up, and the facts that do.
    fn settings(&self) -> BTreeMap<&str, Vec<&Fact>> {
        let declared = |c: &Claim| c.predicate == vocab::TYPE && c.object.entity().is_some_and(|t| t == vocab::TYPE_TYPE || t == vocab::PREDICATE_TYPE);
        let schema: BTreeSet<&str> = self.facts.iter().filter(|f| declared(&f.claim)).map(|f| f.claim.subject.as_str()).collect();
        let mut out: BTreeMap<&str, Vec<&Fact>> = BTreeMap::new();
        for fact in &self.facts {
            // All that is said of a type or predicate; of anything else, only
            // what would make it one.
            if schema.contains(fact.claim.subject.as_str()) || SETTINGS.contains(&fact.claim.predicate.as_str()) {
                out.entry(&fact.claim.subject).or_default().push(fact);
            }
        }
        out
    }

    /// The facts to use here, and what the person syncing should know.
    fn adopted(&self, adopt: &[String]) -> (Vec<&Fact>, Vec<String>) {
        let settings = self.settings();
        let used = |fact: &&Fact| {
            // Who may read this team's facts is never another team's to say.
            fact.claim.predicate != vocab::SCOPE
                && (adopt.contains(&fact.claim.subject)
                    || !settings.get(fact.claim.subject.as_str()).is_some_and(|s| s.iter().any(|f| std::ptr::eq(*f, *fact))))
        };
        let mut notes = Vec::new();
        let left_out: Vec<&str> = settings.keys().copied().filter(|id| !adopt.iter().any(|a| a == id)).collect();
        if !left_out.is_empty() {
            notes.push(format!("how {} sets up {} is not used here. To use it, list the id in `adopt`.", self.header.team, listed(&left_out, 5)));
        }
        let unknown: Vec<&str> = adopt.iter().map(String::as_str).filter(|id| !settings.contains_key(id)).collect();
        if !unknown.is_empty() {
            notes.push(format!("`adopt` names {}, which {} does not set up.", listed(&unknown, 5), self.header.team));
        }
        (self.facts.iter().filter(used).collect(), notes)
    }

    fn records(&self, id: &str, layer: Layer, adopt: &[String]) -> (Vec<Record>, Vec<String>) {
        let (facts, notes) = self.adopted(adopt);
        let records = facts.into_iter().map(|fact| {
            let mut provenance = Provenance::new(id, layer, fact.authority);
            provenance.locator = fact.locator.clone();
            provenance.attributed_to = Some(self.header.team.clone());
            provenance.retrieved_at = Some(self.header.synced_at.clone());
            Record { claim: fact.claim.clone(), provenance }
        });
        (records.collect(), notes)
    }
}

/// Predicates that say how other facts are read, not what is true.
const SETTINGS: &[&str] = &[vocab::CARDINALITY, vocab::RANGE, vocab::SUBTYPE_OF, vocab::BEHAVIOUR, vocab::SUMMARY, vocab::MAPS_TO, vocab::SCOPE];

/// 2 for `v2 of …`.
fn held_version(version: &str) -> Option<u32> {
    version.strip_prefix('v')?.split(' ').next()?.parse().ok()
}

fn hash(lines: &[&str]) -> String {
    let mut text = lines.join("\n");
    text.push('\n');
    hex_sha256(text.as_bytes())
}

/// `a, b and 3 more`
pub(crate) fn listed(names: &[&str], most: usize) -> String {
    let shown = names.iter().take(most).map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ");
    if names.len() > most { format!("{shown} and {} more", names.len() - most) } else { shown }
}

fn check_id(id: &str) -> std::result::Result<(), String> {
    let good = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if good { Ok(()) } else { Err(format!("`{id}` is not an id of ASCII letters, digits, - or _")) }
}

/// A team's name is shown wherever its facts are, so it is one short line.
pub(crate) fn check_name(name: &str) -> std::result::Result<(), String> {
    let good = !name.trim().is_empty() && name.chars().count() <= MAX_NAME && !name.chars().any(char::is_control);
    if good { Ok(()) } else { Err(format!("a team's name is one line of at most {MAX_NAME} characters")) }
}

/// `[[source]] kind = "borrowed"`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Borrowed {
    path: String,
    /// Ids of types and predicates whose set-up in the file counts here too.
    #[serde(default)]
    adopt: Vec<String>,
}

impl ConfiguredSource for Borrowed {
    fn open(&self, cx: &SourceContext) -> Result<Box<dyn Source>> {
        let held = cx.store.sources()?.into_iter().find(|s| s.source_id == cx.info.id).and_then(|s| s.version);
        Ok(Box::new(BorrowedSource { info: cx.info.clone(), path: cx.resolve_path(&self.path), adopt: self.adopt.clone(), held }))
    }

    fn role(&self) -> SourceRole {
        SourceRole::Borrowed
    }
}

struct BorrowedSource {
    info: SourceInfo,
    path: PathBuf,
    adopt: Vec<String>,
    /// The version the store has.
    held: Option<String>,
}

impl Source for BorrowedSource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    fn fetch(&self, _cursor: Option<&str>) -> std::result::Result<Page, SourceError> {
        let invalid = |message| SourceError::Invalid { source_id: self.info.id.clone(), message };
        if !self.path.is_file() {
            return Err(SourceError::Unavailable { source_id: self.info.id.clone(), message: format!("there is no file {}", self.path.display()) });
        }
        let published = Published::read(&self.path).map_err(invalid)?;
        if published.header.id() != self.info.id {
            return Err(invalid(format!("{} holds `{}`, so that must be the source's id", self.path.display(), published.header.id())));
        }
        if let Some(held) = &self.held {
            published.follows(held).map_err(|e| invalid(format!("{}: {e}", self.path.display())))?;
        }
        Ok(published.page(&self.info, &self.adopt))
    }
}

/// The file as it was when a person looked at it.
struct Seen<'a> {
    info: SourceInfo,
    published: &'a Published,
}

impl Source for Seen<'_> {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    fn fetch(&self, _cursor: Option<&str>) -> std::result::Result<Page, SourceError> {
        Ok(self.published.page(&self.info, &[]))
    }
}

/// Who this team is to the others.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Team {
    pub name: String,
    pub id: String,
}

impl Team {
    /// From `[team]` in `teialo.toml`.
    pub fn of(workspace: &Workspace) -> Result<Self> {
        let config = &workspace.config.team;
        let error = |message: String| WorkspaceError::Config(format!("{CONFIG_FILE}: [team]: {message}"));
        let Some(name) = &config.name else {
            return Err(error("the other teams need to know whose facts these are: add `name = \"…\"`, your team's name".into()));
        };
        check_name(name).map_err(error)?;
        let id = match &config.id {
            Some(id) => id.clone(),
            None if name.chars().any(|c| c.is_ascii_alphanumeric()) => slug(name),
            None => return Err(error("no id can be made from the name: add `id = \"…\"`, in ASCII letters, digits, - or _".into())),
        };
        check_id(&id).map_err(error)?;
        Ok(Self { name: name.clone(), id })
    }
}

/// The folder the teams share, from `[team] shared`.
pub fn shared_folder(workspace: &Workspace) -> Option<PathBuf> {
    workspace.config.team.shared.as_deref().map(|path| workspace.resolve_path(path))
}

/// Things of one type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Kind {
    pub name: String,
    /// What they are called, by name.
    pub things: Vec<String>,
    pub facts: usize,
}

/// What publishing a source would share.
#[derive(Clone, Debug, Serialize)]
pub struct Publication {
    pub team: Team,
    pub source: String,
    pub path: PathBuf,
    pub version: u32,
    /// The published version already says all of this, and nothing else.
    pub unchanged: bool,
    pub facts: usize,
    pub kinds: Vec<Kind>,
    /// Left out: `onto:scope` limits who may read them.
    pub withheld: usize,
    /// Left out: nobody has accepted them.
    pub proposals: usize,
    /// Names exactly these facts, so that what a person agreed to is what is shared.
    pub sha256: String,
    #[serde(skip)]
    text: String,
}

/// Why a source is not published unless the person insists.
pub fn own_access(workspace: &Workspace, source: &str) -> Option<&'static str> {
    let config = workspace.source_config(source)?;
    if config.layer == Layer::Local {
        Some("it is this person's own, not the team's")
    } else if workspace.synced_with_own_access(source) {
        Some("it is synced with this person's own access, and the other team may not be allowed to see all of it")
    } else {
        None
    }
}

/// What publishing `source` would write to `folder`, or to the shared folder.
/// `open` is the store without anything `onto:scope` limits.
pub(crate) fn plan(workspace: &Workspace, store: &dyn Store, open: &dyn Store, source: &str, folder: Option<&Path>) -> Result<Publication> {
    let error = |message: String| WorkspaceError::Config(message);
    let team = Team::of(workspace)?;
    if workspace.source_config(source).is_none() {
        return Err(error(format!("unknown source `{source}`")));
    }
    if is_borrowed(source) {
        return Err(error(format!("`{source}` is another team's: only they publish it")));
    }
    let Some(state) = store.sources()?.into_iter().find(|s| s.source_id == source) else {
        return Err(error(format!("`{source}` is not synced yet; run `teialo sync` first")));
    };
    let Some(folder) = folder.map(Path::to_path_buf).or_else(|| shared_folder(workspace)) else {
        return Err(error(format!("where do the teams share files? Pass the folder, or add `shared = \"…\"` to [team] in {CONFIG_FILE}")));
    };
    let (mut facts, mut proposals) = (BTreeMap::new(), 0);
    let all = records_of(store, source)?;
    let visible = records_of(open, source)?;
    let withheld = all.len() - visible.len();
    for Record { claim, provenance } in visible {
        if provenance.authority == Authority::Proposed {
            proposals += 1;
            continue;
        }
        facts
            .insert((claim.subject.clone(), claim.predicate.clone(), claim.id()), Fact { claim, authority: provenance.authority, locator: provenance.locator });
    }
    let facts: Vec<Fact> = facts.into_values().collect();
    let path = folder.join(&team.id).join(format!("{source}.jsonl"));
    let path = path.strip_prefix(".").map(Path::to_path_buf).unwrap_or(path);
    let before = match path.exists() {
        true => Some(Published::read(&path).map_err(|e| error(format!("the version published before cannot be continued: {e}. Put it back as it was first")))?),
        false => None,
    };
    if let Some(before) = &before
        && before.header.id() != format!("{}/{source}", team.id)
    {
        return Err(error(format!("{} holds `{}`, which is not yours to replace", path.display(), before.header.id())));
    }
    if facts.is_empty() && before.is_none() {
        let why = if withheld + proposals > 0 { ": every fact in it is limited to some readers, or not accepted yet" } else { "" };
        return Err(error(format!("`{source}` has nothing to share{why}")));
    }
    let unchanged = before.as_ref().is_some_and(|b| b.facts == facts && b.header.team == team.name);
    let header = Header {
        teialo: "facts".into(),
        format: FORMAT,
        team: team.name.clone(),
        team_id: team.id.clone(),
        source: source.into(),
        version: before.as_ref().map_or(1, |b| b.header.version + u32::from(!unchanged)),
        published_at: workspace.now(),
        synced_at: state.synced_at,
        previous: before.map(|b| b.sha256),
        facts: facts.len(),
    };
    let mut lines = vec![json(&header)?];
    for fact in &facts {
        lines.push(json(fact)?);
    }
    let sha256 = hex_sha256(lines[1..].join("\n").as_bytes());
    let trailer = Trailer { sha256: hash(&lines.iter().map(String::as_str).collect::<Vec<_>>()) };
    lines.push(json(&trailer)?);
    let kinds = kinds(facts.iter().map(|f| &f.claim), store, workspace)?;
    let version = header.version;
    Ok(Publication {
        team,
        source: source.into(),
        path,
        version,
        unchanged,
        facts: facts.len(),
        kinds,
        withheld,
        proposals,
        sha256,
        text: lines.join("\n") + "\n",
    })
}

/// Write what [`plan`] found. A reader sees the old file or the new one, never
/// half of one.
pub(crate) fn publish(plan: &Publication) -> Result<()> {
    if plan.unchanged {
        return Ok(());
    }
    let folder = plan.path.parent().expect("a file in a folder");
    std::fs::create_dir_all(folder)?;
    let partial = folder.join(format!(".{}.{}.partial", plan.source, std::process::id()));
    let written = std::fs::write(&partial, &plan.text).and_then(|()| std::fs::rename(&partial, &plan.path));
    if written.is_err() {
        _ = std::fs::remove_file(&partial);
    }
    Ok(written?)
}

fn json(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|e| WorkspaceError::Config(e.to_string()))
}

fn records_of(store: &dyn Store, source: &str) -> Result<Vec<Record>> {
    let mut out = Vec::new();
    for subject in store.subjects()? {
        out.extend(store.records_about(&subject)?.into_iter().filter(|r| r.provenance.source_id == source));
    }
    Ok(out)
}

/// The things `claims` are about, by type; named by them, or else as here.
fn kinds<'a>(claims: impl Iterator<Item = &'a Claim>, store: &dyn Store, workspace: &Workspace) -> Result<Vec<Kind>> {
    #[derive(Default)]
    struct Thing<'a> {
        name: Option<&'a str>,
        kind: Option<&'a str>,
        facts: usize,
    }
    let mut things: BTreeMap<&str, Thing> = BTreeMap::new();
    for claim in claims {
        let thing = things.entry(&claim.subject).or_default();
        thing.facts += 1;
        match claim.predicate.as_str() {
            vocab::LABEL => thing.name = thing.name.or(claim.object.as_text()),
            vocab::TYPE => thing.kind = thing.kind.or(claim.object.entity()),
            _ => {}
        }
    }
    let here = |id: &str| -> Result<Option<String>> {
        Ok(workspace.resolver(None).resolve_entity(id, &store.records_about(id)?, &Default::default()).text(vocab::LABEL).map(str::to_string))
    };
    let mut out: BTreeMap<String, Kind> = BTreeMap::new();
    for (id, thing) in &things {
        let name = match thing.kind {
            Some(vocab::TYPE_TYPE) => "Kinds of thing".into(),
            Some(vocab::PREDICATE_TYPE) => "Kinds of fact".into(),
            Some(kind) => match things.get(kind).and_then(|t| t.name) {
                Some(name) => name.to_string(),
                None => here(kind)?.unwrap_or_else(|| kind.to_string()),
            },
            None => "No kind given".into(),
        };
        let kind = out.entry(name.clone()).or_insert_with(|| Kind { name, things: Vec::new(), facts: 0 });
        kind.facts += thing.facts;
        kind.things.push(match thing.name {
            Some(name) => name.to_string(),
            None => here(id)?.unwrap_or_else(|| id.to_string()),
        });
    }
    let mut out: Vec<Kind> = out.into_values().collect();
    out.iter_mut().for_each(|k| k.things.sort());
    out.sort_by(|a, b| b.things.len().cmp(&a.things.len()).then_with(|| a.name.cmp(&b.name)));
    Ok(out)
}

/// A file another team put in the shared folder.
#[derive(Clone, Debug, Serialize)]
pub struct Offer {
    pub path: PathBuf,
    /// The id it has here, `team/source`.
    pub id: String,
    /// Why it cannot be borrowed, or what it is.
    pub problem: Option<String>,
    pub header: Option<Header>,
    /// The version held here, once borrowed and synced.
    pub held: Option<u32>,
    pub borrowed: bool,
}

/// What the other teams have published in the shared folder.
pub(crate) fn offers(workspace: &Workspace, store: &dyn Store) -> Result<Vec<Offer>> {
    let folder = shared_folder(workspace)
        .ok_or_else(|| WorkspaceError::Config(format!("where do the teams share files? Add `shared = \"…\"` to [team] in {CONFIG_FILE}")))?;
    let own = Team::of(workspace).ok().map(|team| team.id);
    let held: BTreeMap<String, Option<String>> = store.sources()?.into_iter().map(|s| (s.source_id, s.version)).collect();
    let mut paths = Vec::new();
    for team in std::fs::read_dir(&folder).map_err(|e| WorkspaceError::Config(format!("cannot read the shared folder {}: {e}", folder.display())))? {
        let team = team?;
        if team.file_type()?.is_dir() && own.as_deref() != team.file_name().to_str() {
            for file in std::fs::read_dir(team.path())? {
                paths.push(file?.path());
            }
        }
    }
    paths.retain(|p| p.extension().is_some_and(|e| e == "jsonl"));
    paths.sort();
    let offers = paths.into_iter().map(|path| {
        let part = |p: Option<&std::ffi::OsStr>| p.unwrap_or_default().to_string_lossy().into_owned();
        let named = format!("{}/{}", part(path.parent().and_then(Path::file_name)), part(path.file_stem()));
        let read = Published::read(&path);
        let id = read.as_ref().map_or(named, |p| p.header.id());
        let version = held.get(&id).and_then(|v| held_version(v.as_deref()?));
        Offer {
            borrowed: workspace.source_config(&id).is_some(),
            held: version,
            problem: read.as_ref().err().cloned(),
            header: read.ok().map(|p| p.header),
            id,
            path,
        }
    });
    Ok(offers.collect())
}

/// What borrowing a file would bring.
#[derive(Clone, Debug, Serialize)]
pub struct Loan {
    /// Of the file, so that what a person agreed to is what they get.
    pub sha256: String,
    pub header: Header,
    pub id: String,
    pub facts: usize,
    pub kinds: Vec<Kind>,
    /// Things both teams describe. The same id is the same thing.
    pub shared: Vec<String>,
    /// Of those, the ones on which the teams would disagree.
    pub disagreements: Vec<String>,
    /// Types and predicates whose set-up is left out until adopted.
    pub settings: Vec<String>,
    #[serde(skip)]
    path: String,
    #[serde(skip)]
    published: Published,
}

/// The path to write in `teialo.toml`, and the file: `from` is a path, or the
/// id of something in the shared folder.
fn locate(workspace: &Workspace, from: &str) -> Result<(String, PathBuf)> {
    if let Some(shared) = &workspace.config.team.shared
        && let Some((team, source)) = from.split_once('/')
        && check_id(team).and(check_id(source)).is_ok()
    {
        let path = format!("{}/{team}/{source}.jsonl", shared.trim_end_matches('/'));
        return Ok((path.clone(), workspace.resolve_path(&path)));
    }
    // As typed, so from where the person is; the settings are read from the root.
    let path = Path::new(from);
    let written = match path.is_absolute() || std::fs::canonicalize(".").ok() == std::fs::canonicalize(&workspace.root).ok() {
        true => from.to_string(),
        false => std::path::absolute(path)?.display().to_string(),
    };
    Ok((written, path.to_path_buf()))
}

pub(crate) fn look(workspace: &Workspace, store: &dyn Store, from: &str) -> Result<Loan> {
    let (written, path) = locate(workspace, from)?;
    let published = Published::read(&path).map_err(WorkspaceError::Config)?;
    let id = published.header.id();
    if workspace.source_config(&id).is_some() {
        return Err(WorkspaceError::Config(format!("`{id}` is already borrowed; `teialo sync` gets its newest version")));
    }
    if Team::of(workspace).is_ok_and(|team| team.id == published.header.team_id) {
        return Err(WorkspaceError::Config(format!("`{id}` is what your own team published")));
    }
    let (records, _) = published.records(&id, Layer::Central, &[]);
    let (schema, resolver) = (workspace.schema(store)?, workspace.resolver(Some(workspace.now())));
    let mut subjects: BTreeMap<&str, Vec<Record>> = BTreeMap::new();
    for record in &records {
        subjects.entry(&record.claim.subject).or_default().push(record.clone());
    }
    let (mut shared, mut disagreements) = (Vec::new(), Vec::new());
    for (subject, theirs) in subjects {
        let mut all = store.records_about(subject)?;
        if all.is_empty() {
            continue;
        }
        shared.push(subject.to_string());
        let conflicts = |records: &[Record]| resolver.resolve_entity(subject, records, &schema).properties.iter().filter(|p| p.conflict.is_some()).count();
        let before = conflicts(&all);
        all.extend(theirs);
        if conflicts(&all) > before {
            disagreements.push(subject.to_string());
        }
    }
    let settings = published.settings().keys().map(|id| id.to_string()).collect();
    let kinds = kinds(records.iter().map(|r| &r.claim), store, workspace)?;
    let (sha256, header) = (published.sha256.clone(), published.header.clone());
    Ok(Loan { sha256, header, id, facts: records.len(), kinds, shared, disagreements, settings, path: written, published })
}

/// Add what [`look`] found to `teialo.toml` and to `store`: those facts, also
/// when the file has changed since. The next sync gets what it has by then.
pub(crate) fn borrow(workspace: &Workspace, store: &mut dyn Store, loan: &Loan) -> Result<()> {
    let config = workspace.root.join(CONFIG_FILE);
    let before = std::fs::read_to_string(&config)?;
    // A JSON string is a valid TOML string.
    let table = format!("[[source]]\nid = {}\nlayer = \"central\"\nkind = \"{KIND}\"\npath = {}\n", json(&loan.id)?, json(&loan.path)?);
    let text = format!("{}\n\n{table}", before.trim_end());
    let settings = toml::from_str::<crate::config::Config>(&text).map_err(|e| WorkspaceError::Config(format!("{}: {e}", config.display())))?;
    let source = settings.sources.last().expect("the one just added");
    let info = SourceInfo { id: source.id.clone(), kind: source.kind.clone(), layer: source.layer };
    // First the settings: a sync removes a source they do not have.
    std::fs::write(&config, &text)?;
    if let Err(error) = workspace.fetch(store, source, &Seen { info, published: &loan.published }) {
        std::fs::write(&config, before)?;
        return Err(error);
    }
    Ok(())
}

/// `value` without what only other teams say.
pub(crate) fn only_others(sources: &[Provenance]) -> bool {
    !sources.is_empty() && sources.iter().all(|p| is_borrowed(&p.source_id))
}

/// A view without the values only other teams state. Disagreements stay.
pub(crate) fn own_values(mut view: teialo_core::EntityView) -> teialo_core::EntityView {
    for property in view.properties.iter_mut().filter(|p| p.conflict.is_none()) {
        property.values.retain(|v| !only_others(&v.sources));
    }
    view.properties.retain(|p| !p.values.is_empty() || p.conflict.is_some() || !p.pending.is_empty());
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(version: u32, previous: Option<&str>, facts: &[&str]) -> String {
        let previous = previous.map(|p| format!("\"previous\":\"{p}\",")).unwrap_or_default();
        let header = format!(
            "{{\"teialo\":\"facts\",\"format\":1,\"team\":\"Analytics\",\"team_id\":\"analytics\",\"source\":\"repo\",\"version\":{version},\"published_at\":\"2026-01-01T00:00:00Z\",\"synced_at\":\"2026-01-01T00:00:00Z\",{previous}\"facts\":{}}}",
            facts.len()
        );
        let lines: Vec<&str> = std::iter::once(header.as_str()).chain(facts.iter().copied()).collect();
        format!("{}\n{{\"sha256\":\"{}\"}}\n", lines.join("\n"), hash(&lines))
    }

    const FACT: &str = r#"{"claim":{"subject":"a","predicate":"onto:label","object":{"literal":"A"}},"authority":"reviewed"}"#;

    #[test]
    fn any_change_or_cut_is_noticed_but_not_line_endings() {
        let good = file(1, None, &[FACT, &FACT.replace("\"A\"", "\"B\"")]);
        let read = Published::parse(&good).unwrap();
        assert_eq!((read.facts.len(), read.header.id().as_str()), (2, "analytics/repo"));
        assert_eq!(Published::parse(&good.replace('\n', "\r\n")).unwrap().sha256, read.sha256);
        for at in 1..good.len() - 1 {
            assert!(Published::parse(&good[..at]).is_err(), "cut at {at}");
        }
        for (from, to) in [("\"A\"", "\"C\""), ("reviewed", "observed"), ("Analytics", "Finance"), ("\"version\":1", "\"version\":9")] {
            assert!(Published::parse(&good.replacen(from, to, 1)).unwrap_err().contains("damaged"), "{from}");
        }
        assert!(Published::parse(&good.replace("\"format\":1", "\"format\":2,\"new\":1")).unwrap_err().contains("format 2"));
        assert!(Published::parse("").is_err() && Published::parse("{}\n{}\n").is_err());
    }

    #[test]
    fn a_file_that_poses_as_something_else_is_refused() {
        let good = file(1, None, &[FACT]);
        for (from, to) in [("\"analytics\"", "\"a/b\""), ("\"repo\"", "\"../x\""), ("\"Analytics\"", "\"A\\nB\""), ("reviewed", "proposed")] {
            let lines = good.replacen(from, to, 1);
            let lines: Vec<&str> = lines.lines().take(2).collect();
            let forged = format!("{}\n{{\"sha256\":\"{}\"}}\n", lines.join("\n"), hash(&lines));
            assert!(Published::parse(&forged).is_err(), "{to}");
        }
    }

    #[test]
    fn only_a_version_that_follows_replaces_the_one_held() {
        let read = |text: String| Published::parse(&text).unwrap();
        let one = read(file(1, None, &[FACT]));
        let two = read(file(2, Some(&one.sha256), &[]));
        let three = read(file(3, Some(&two.sha256), &[FACT]));
        for (new, held) in [(&one, &one), (&two, &one), (&three, &two), (&three, &one)] {
            new.follows(&held.version()).unwrap();
        }
        let why = |new: &Published, held: &Published| new.follows(&held.version()).unwrap_err();
        assert!(why(&one, &two).contains("version 1, older than version 2"));
        assert!(why(&read(file(2, Some(&one.sha256), &[FACT])), &two).contains("another version 2"));
        assert!(why(&read(file(2, Some("0"), &[FACT])), &one).contains("does not follow from version 1"));
    }
}
