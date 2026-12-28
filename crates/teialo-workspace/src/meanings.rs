//! One word, several meanings: teams that count the same thing differently.
//!
//! Two teams can both be right about what a customer is. Each meaning is then
//! an entity of its own, related to the shared word, and none of them wins by
//! source priority. A pack names the relationships in a behaviour:
//!
//! ```yaml
//! behaviours:
//!   - section: Concepts
//!     types: [BusinessConcept]
//!     meanings: { of: meaning_of, counted_by: counts, default: default_meaning }
//! ```
//!
//! What the word alone means to a team is, in this order:
//!
//! 1. the team's choice, in its own pack ([`FILE`]):
//!    `meanings: { concept:customer: concept:buyer }`;
//! 2. the shared default, a `default` relationship from the word, stated by a
//!    source of the central layer; one stated elsewhere is not used;
//! 3. nothing: the agent asks, and never guesses.
//!
//! Like a layout, a choice is configuration, not a fact: it is read from the
//! workspace's own pack only, and one in a pack from elsewhere does nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use schemars::JsonSchema;
use serde::Serialize;
use teialo_core::{Authority, Layer, Record, vocab};
use teialo_store::Store;

use crate::behaviours::Behaviours;
use crate::compact;
use crate::config::SourceConfig;
use crate::pack::{self, PackFile};
use crate::workspace::{Result, Workspace, WorkspaceError};

/// The file in the pack that [`choose`] writes.
pub const FILE: &str = "meanings.yaml";
pub(crate) const ABOUT: &str = "What shared words mean to this team. Written by `teialo meanings use` and `teialo app`; a choice is not a fact.";
/// Meanings and counters listed one by one; more are counted.
const MAX_LISTED: usize = 10;
const DEFINITION_CHARS: usize = 300;

/// Who said what a word means here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// This team, in its own pack.
    Team(String),
    /// A central source, whose id is second.
    Shared(String, String),
    /// Nobody, or not usably: why, for the agent to ask.
    Unset(String),
}

impl Choice {
    /// The meaning the word has here.
    pub fn meaning(&self) -> Option<&str> {
        match self {
            Self::Team(id) | Self::Shared(id, _) => Some(id),
            Self::Unset(_) => None,
        }
    }

    /// Who chose, or why the agent has to ask.
    pub fn why(&self) -> String {
        match self {
            Self::Team(_) => "this team's choice".into(),
            Self::Shared(_, source) => format!("the shared default ({source}); this team has not chosen"),
            Self::Unset(why) => format!("{why}: ask the user which one they mean, do not guess"),
        }
    }
}

/// A word with several meanings.
#[derive(Clone, Debug)]
pub struct Word {
    pub meanings: BTreeSet<String>,
    pub choice: Choice,
    /// A source outside the central layer that states another default.
    pub unused_default: Option<String>,
}

/// What a word means here, and what else it can mean.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct WordMeanings {
    /// `concept:customer "Customer"`
    pub word: String,
    /// The meaning the word alone has for this team; ask when absent.
    #[serde(rename = "use", default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<String>,
    pub why: String,
    /// Every meaning, the one to use first: id, name, definition, and what counts it.
    pub meanings: Vec<String>,
}

impl WordMeanings {
    /// Whether `line` of [`WordMeanings::meanings`] is the one to use.
    pub fn is_chosen(&self, line: &str) -> bool {
        self.chosen.as_deref().and_then(|id| line.strip_prefix(id)).is_some_and(|rest| rest.is_empty() || rest.starts_with(' ') || rest.starts_with(": "))
    }
}

/// One meaning of a word.
#[derive(Clone, Debug, Serialize)]
pub struct Meaning {
    pub id: String,
    pub label: Option<String>,
    pub definition: Option<String>,
    pub counted_by: Vec<String>,
}

/// The words of a graph that have meanings.
#[derive(Clone, Debug, Default)]
pub struct Meanings {
    /// When: what a meaning says is what it said then.
    instant: String,
    words: BTreeMap<String, Word>,
    /// Meaning → what counts it.
    counters: BTreeMap<String, BTreeSet<String>>,
    /// What counts something → the meanings, or words, it counts.
    counted: BTreeMap<String, BTreeSet<String>>,
}

/// The relationships with `predicate` that hold at `instant`. They are read
/// as stated, not resolved: source priority must not drop a meaning.
fn related(store: &dyn Store, predicate: &str, instant: &str) -> Result<Vec<Record>> {
    let mut records = store.records_with_predicate(predicate)?;
    records.retain(|r| r.provenance.authority != Authority::Proposed && r.claim.valid.holds_at(instant) && r.claim.object.entity().is_some());
    Ok(records)
}

impl Meanings {
    /// As they are at `instant`.
    pub fn load(workspace: &Workspace, store: &dyn Store, behaviours: &Behaviours, instant: &str) -> Result<Self> {
        let mut found: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for m in behaviours.meanings() {
            for r in related(store, &m.of, instant)? {
                let word = r.claim.object.entity().expect("a relationship");
                if word != r.claim.subject {
                    found.entry(word.to_string()).or_default().insert(r.claim.subject);
                }
            }
        }
        let mut out = Self { instant: instant.to_string(), ..Default::default() };
        if found.is_empty() {
            return Ok(out);
        }
        for predicate in behaviours.meanings().filter_map(|m| m.counted_by.as_deref()).collect::<BTreeSet<_>>() {
            for r in related(store, predicate, instant)? {
                let target = r.claim.object.entity().expect("a relationship").to_string();
                if found.contains_key(&target) || found.values().any(|m| m.contains(&target)) {
                    out.counters.entry(target.clone()).or_default().insert(r.claim.subject.clone());
                    out.counted.entry(r.claim.subject).or_default().insert(target);
                }
            }
        }
        let chosen = choices(workspace)?;
        let mut defaults: BTreeMap<String, Vec<Record>> = BTreeMap::new();
        for predicate in behaviours.meanings().filter_map(|m| m.default.as_deref()).collect::<BTreeSet<_>>() {
            // What a word means here by default is not another team's to say.
            for r in related(store, predicate, instant)?.into_iter().filter(|r| !crate::sharing::is_borrowed(&r.provenance.source_id)) {
                defaults.entry(r.claim.subject.clone()).or_default().push(r);
            }
        }
        for (word, meanings) in found {
            let (shared, elsewhere): (Vec<Record>, Vec<Record>) =
                defaults.remove(&word).unwrap_or_default().into_iter().partition(|r| r.provenance.layer == Layer::Central);
            let choice = match chosen.get(&word) {
                Some(id) if meanings.contains(id) => Choice::Team(id.clone()),
                // Not named: this reader may not be allowed to see it.
                Some(_) => Choice::Unset("this team's choice is not one of these meanings".into()),
                None => shared_default(&shared, &meanings, &workspace.config.resolution.priority),
            };
            let unused =
                elsewhere.into_iter().find(|r| r.claim.object.entity() != choice.meaning() && r.claim.object.entity().is_some_and(|o| meanings.contains(o)));
            out.words.insert(word, Word { meanings, choice, unused_default: unused.map(|r| r.provenance.source_id) });
        }
        Ok(out)
    }

    /// The words with several meanings, by id.
    pub fn words(&self) -> &BTreeMap<String, Word> {
        &self.words
    }

    /// The words `id` is a meaning of.
    pub fn words_of<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a str> {
        self.words.iter().filter(move |(_, w)| w.meanings.contains(id)).map(|(word, _)| word.as_str())
    }

    /// In a few words, for a line about `id`: what it means here, or what it is a meaning of.
    pub fn note(&self, id: &str) -> Option<String> {
        if let Some(word) = self.words.get(id) {
            let n = word.meanings.len();
            let several = format!("{n} meaning{}", if n == 1 { "" } else { "s" });
            return Some(match word.choice.meaning() {
                Some(meaning) => format!("{several}; here it means {meaning}"),
                None => format!("{several}: ask which one"),
            });
        }
        let words: Vec<&str> = self.words_of(id).collect();
        (!words.is_empty()).then(|| format!("one meaning of {}", words.join(", ")))
    }

    /// Every meaning of `word`, the one to use first.
    pub fn described(&self, workspace: &Workspace, store: &dyn Store, word: &str) -> Result<Vec<Meaning>> {
        let Some(known) = self.words.get(word) else { return Ok(Vec::new()) };
        let schema = workspace.schema(store)?;
        let mut order: Vec<&String> = known.meanings.iter().collect();
        order.sort_by_key(|m| Some(m.as_str()) != known.choice.meaning());
        let describe = |id: &String| -> Result<Meaning> {
            let view = workspace.resolver(Some(self.instant.clone())).resolve_entity(id, &store.records_about(id)?, &schema);
            let disputed = view.property(vocab::DEFINITION).is_some_and(|p| p.values.is_empty() && p.conflict.is_some());
            Ok(Meaning {
                id: id.clone(),
                label: view.text(vocab::LABEL).map(str::to_string),
                definition: if disputed {
                    Some("sources disagree on the definition (UNRESOLVED)".into())
                } else {
                    view.text(vocab::DEFINITION).map(str::to_string)
                },
                counted_by: self.counters.get(id).into_iter().flatten().cloned().collect(),
            })
        };
        order.into_iter().map(describe).collect()
    }

    /// What the word means here, with every meaning on a line of its own.
    pub fn explain(&self, workspace: &Workspace, store: &dyn Store, id: &str) -> Result<Option<WordMeanings>> {
        let Some(word) = self.words.get(id) else { return Ok(None) };
        let named = |id: &str, label: Option<&str>| match label.filter(|l| *l != id) {
            Some(label) => format!("{id} \"{label}\"{}", compact::instruction_marker(label)),
            None => id.to_string(),
        };
        let described = self.described(workspace, store, id)?;
        let mut meanings: Vec<String> = described
            .iter()
            .take(MAX_LISTED)
            .map(|m| {
                let definition =
                    m.definition.as_ref().map(|d| format!(": {}{}", compact::clip(d, DEFINITION_CHARS), compact::instruction_marker(d))).unwrap_or_default();
                let counters: Vec<&str> = m.counted_by.iter().map(String::as_str).collect();
                let counted = if counters.is_empty() { String::new() } else { format!(" (counted by {})", listed(&counters)) };
                format!("{}{definition}{counted}", named(&m.id, m.label.as_deref()))
            })
            .collect();
        if described.len() > MAX_LISTED {
            meanings.push(format!("+{} more", described.len() - MAX_LISTED));
        }
        let mut why = word.choice.why();
        if let Some(source) = &word.unused_default {
            why.push_str(&format!(". {source} states another default, which is not used: only a central source can set one"));
        }
        let view = workspace.resolver(Some(self.instant.clone())).resolve_entity(id, &store.records_about(id)?, &workspace.schema(store)?);
        Ok(Some(WordMeanings { word: named(id, view.text(vocab::LABEL)), chosen: word.choice.meaning().map(str::to_string), why, meanings }))
    }

    /// Where `ids` count different meanings of one word, one line per word.
    pub fn mixed<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let mut by_word: BTreeMap<&str, BTreeMap<&str, BTreeSet<&str>>> = BTreeMap::new();
        for id in ids {
            for meaning in self.counted.get(id).into_iter().flatten() {
                // One that counts the word itself does not say which meaning.
                let own = self.words.get_key_value(meaning).map(|(word, _)| word.as_str());
                for word in self.words_of(meaning).chain(own) {
                    by_word.entry(word).or_default().entry(meaning).or_default().insert(id);
                }
            }
        }
        let line = |(word, counted): (&str, BTreeMap<&str, BTreeSet<&str>>)| {
            let parts: Vec<String> = counted
                .iter()
                .map(|(meaning, ids)| {
                    let ids = listed(&ids.iter().copied().collect::<Vec<_>>());
                    if *meaning == word { format!("{ids} without saying which") } else { format!("{ids} → {meaning}") }
                })
                .collect();
            format!(
                "Different meanings of {word} are counted here: {}. Say which each number counts; do not add, compare or divide them as if they were the same.",
                parts.join("; ")
            )
        };
        by_word.into_iter().filter(|(_, counted)| counted.len() > 1).map(line).collect()
    }
}

fn listed(ids: &[&str]) -> String {
    let more = if ids.len() > MAX_LISTED { format!(" and {} more", ids.len() - MAX_LISTED) } else { String::new() };
    format!("{}{more}", ids.iter().take(MAX_LISTED).copied().collect::<Vec<_>>().join(", "))
}

/// The default the central sources state. Where they differ, the one with the
/// highest priority; without a priority between them, none.
fn shared_default(stated: &[Record], meanings: &BTreeSet<String>, priority: &[String]) -> Choice {
    let rank = |r: &Record| priority.iter().position(|id| *id == r.provenance.source_id).unwrap_or(usize::MAX);
    let Some(best) = stated.iter().map(rank).min() else { return Choice::Unset("nobody has chosen a meaning".into()) };
    let best: Vec<&Record> = stated.iter().filter(|r| rank(r) == best).collect();
    let ids: BTreeSet<&str> = best.iter().filter_map(|r| r.claim.object.entity()).collect();
    match (ids.first(), ids.len()) {
        (Some(id), 1) if meanings.contains(*id) => Choice::Shared(id.to_string(), best[0].provenance.source_id.clone()),
        (_, 1) => Choice::Unset("the shared default is not one of these meanings".into()),
        _ => Choice::Unset("the shared sources state different defaults".into()),
    }
}

/// Refuse a default from a source that cannot set one: it would look recorded
/// and do nothing.
pub(crate) fn check_default(behaviours: &Behaviours, target: &SourceConfig, predicate: &str) -> std::result::Result<(), String> {
    if target.layer != Layer::Central && behaviours.meanings().any(|m| m.default.as_deref() == Some(predicate)) {
        return Err("sets the default meaning for every team, which only the central pack can do. For this team alone, use `teialo meanings use`".into());
    }
    Ok(())
}

/// The choices in [`FILE`], and those in the other files of the pack.
fn chosen_in(dir: &Path) -> Result<[BTreeMap<String, String>; 2]> {
    let [mut own, mut others] = [BTreeMap::new(), BTreeMap::new()];
    for (name, file) in pack::read_files(dir)? {
        if name == FILE { own = file.meanings } else { others.extend(file.meanings) }
    }
    Ok([own, others])
}

/// What this team chose: word → meaning. [`FILE`] wins over another file of
/// the pack.
pub fn choices(workspace: &Workspace) -> Result<BTreeMap<String, String>> {
    let Ok((_, dir)) = workspace.proposal_target() else { return Ok(workspace.meanings.clone()) };
    let [own, mut chosen] = chosen_in(&dir)?;
    chosen.extend(own);
    Ok(chosen)
}

/// Keep this team's choice for `word` in [`FILE`], or with `None` go back to
/// the shared default. Gives the file, to commit.
pub fn choose(workspace: &Workspace, store: &dyn Store, word: &str, meaning: Option<&str>) -> Result<String> {
    let invalid = |message: String| Err(WorkspaceError::Config(message));
    let (_, dir) = workspace.proposal_target()?;
    if let Some(meaning) = meaning {
        let meanings = Meanings::load(workspace, store, &Behaviours::load(workspace, store)?, &workspace.now())?;
        match meanings.words.get(word) {
            None => return invalid(format!("`{word}` has no meanings to choose from")),
            Some(known) if !known.meanings.contains(meaning) => {
                let known: Vec<&str> = known.meanings.iter().map(String::as_str).collect();
                return invalid(format!("`{meaning}` is not a meaning of `{word}`; there are {}", known.join(", ")));
            }
            Some(_) => {}
        }
    }
    let path = dir.join(FILE);
    let mut file: PackFile = pack::read_file(&path)?;
    match meaning {
        Some(meaning) => _ = file.meanings.insert(word.to_string(), meaning.to_string()),
        None => {
            // Taking out ours would only bring that one back.
            if chosen_in(&dir)?[1].contains_key(word) {
                return invalid(format!("a choice for `{word}` is in another file of the pack; remove it there"));
            }
            if file.meanings.remove(word).is_none() {
                return invalid(format!("this team has not chosen a meaning for `{word}`"));
            }
        }
    }
    pack::write_file(&path, ABOUT, &file)?;
    Ok(path.to_string_lossy().into_owned())
}
