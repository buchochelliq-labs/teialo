//! A person adds facts in their own words, as many as they like.
//!
//! [`plan`] turns rows of thing, what it says and value into claims: names
//! become the ids the graph already has, and what it does not have yet, a
//! thing, a kind of thing or a predicate, is declared along with the facts.
//! It writes nothing. [`write()`] does, to [`FILE`] in the workspace's pack, for
//! the person to commit; an agent goes through [`crate::proposals`] instead.
//!
//! All rows are written or none are.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use teialo_core::{Cardinality, Object, vocab};
use teialo_store::Store;

use crate::behaviours::Behaviours;
use crate::compact;
use crate::pack::{self, ClaimDef, EntityDef, OneOrMany, PackFile, PredicateDef, TypeDef};
use crate::proposals::{self, PredicateSuggestion, ProposalRequest};
use crate::workspace::{Result, SyncOptions, SyncOutcome, Workspace, WorkspaceError};

/// The file in the pack that [`write()`] adds to.
pub const FILE: &str = "added.yaml";
const ABOUT: &str = "Facts added by people with `teialo add` or `teialo app`. Review in version control; comments here are not kept.";
/// Most rows in one go.
pub const MAX_ROWS: usize = 2_000;
const MAX_TEXT: usize = 4_000;

/// One row, as a person writes it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewFact {
    /// A thing's id, label or alias; anything else is a new thing.
    pub thing: String,
    /// For a new thing, or one without a type: what kind of thing it is.
    #[serde(default)]
    pub kind: Option<String>,
    /// A predicate's id or label, or a new one in plain words.
    pub says: String,
    pub value: String,
}

/// What a row would record.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlannedFact {
    /// Row number, from 1.
    pub row: usize,
    pub thing: String,
    pub label: String,
    pub new_thing: bool,
    /// The type to state for the thing, when the graph has none for it.
    pub kind: Option<String>,
    pub kind_label: Option<String>,
    pub new_kind: bool,
    pub predicate: String,
    pub predicate_label: String,
    pub new_predicate: bool,
    /// Declared predicates that may fit better than a new one.
    pub similar: Vec<PredicateSuggestion>,
    pub object: Object,
    /// Other values the graph already has, with their sources, where only one
    /// can hold: adding this one makes a disagreement.
    pub disagrees_with: Vec<String>,
    /// The workspace's pack, or an earlier row, already says exactly this.
    pub already_said: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Problem {
    pub row: usize,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Plan {
    pub facts: Vec<PlannedFact>,
    /// Nothing can be written while there are any.
    pub problems: Vec<Problem>,
}

impl Plan {
    /// How many rows say something new.
    pub fn new_facts(&self) -> usize {
        self.facts.iter().filter(|f| !f.already_said).count()
    }
}

/// `Refund policy (EU)` → `refund-policy-eu`; empty when there is no letter or digit.
fn slug(text: &str, separator: char) -> String {
    let words: Vec<String> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
    words.join(&separator.to_string())
}

/// `refund policy` → `RefundPolicy`.
fn type_id(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter_map(|word| {
            let mut chars = word.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect::<String>())
        })
        .collect()
}

/// Names compared without case or extra spaces.
fn key(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// A person's word for a predicate Teialo reserves.
fn reserved(says: &str) -> Option<&'static str> {
    match key(says).as_str() {
        "definition" | "means" | "meaning" => Some(vocab::DEFINITION),
        "alias" | "also called" | "also known as" => Some(vocab::ALIAS),
        "label" | "name" => Some(vocab::LABEL),
        _ => None,
    }
}

/// The names in use: what a person's words can refer to.
#[derive(Default)]
struct Names {
    ids: BTreeSet<String>,
    /// Label or alias → things.
    things: BTreeMap<String, BTreeSet<String>>,
    labels: BTreeMap<String, String>,
    /// Thing → its types.
    types_of: BTreeMap<String, BTreeSet<String>>,
    /// Id or label → type.
    types: BTreeMap<String, String>,
    /// Id or label → predicate.
    predicates: BTreeMap<String, String>,
    /// Predicates that link to other things, in the schema or in use.
    links: BTreeSet<String>,
    /// Predicates that hold text, in the schema or in use.
    texts: BTreeSet<String>,
    /// Predicate → the type its values must have.
    ranges: BTreeMap<String, String>,
}

impl Names {
    fn load(store: &dyn Store) -> Result<Self> {
        let mut names = Self::default();
        let mut records = Vec::new();
        for id in store.subjects()? {
            records.extend(store.records_about(&id)?);
        }
        let (mut declared_types, mut declared_predicates) = (BTreeSet::new(), BTreeSet::new());
        for r in &records {
            if r.claim.predicate == vocab::TYPE {
                match r.claim.object.entity() {
                    Some(vocab::TYPE_TYPE) => _ = declared_types.insert(r.claim.subject.clone()),
                    Some(vocab::PREDICATE_TYPE) => _ = declared_predicates.insert(r.claim.subject.clone()),
                    Some(kind) => {
                        names.types.entry(key(kind)).or_insert_with(|| kind.to_string());
                        names.types_of.entry(r.claim.subject.clone()).or_default().insert(kind.to_string());
                    }
                    None => {}
                }
            }
        }
        for r in &records {
            let (id, predicate) = (&r.claim.subject, r.claim.predicate.as_str());
            let name = r.claim.object.as_text().filter(|_| [vocab::LABEL, vocab::ALIAS, vocab::HIDDEN_ALIAS].contains(&predicate));
            if declared_types.contains(id) || declared_predicates.contains(id) {
                let known = if declared_types.contains(id) { &mut names.types } else { &mut names.predicates };
                known.insert(key(id), id.clone());
                if let Some(name) = name {
                    known.entry(key(name)).or_insert_with(|| id.clone());
                }
                if predicate == vocab::RANGE
                    && let Some(range) = r.claim.object.as_text()
                {
                    if range == "literal" {
                        names.texts.insert(id.clone());
                    } else {
                        names.links.insert(id.clone());
                        names.ranges.insert(id.clone(), range.to_string());
                    }
                }
            } else {
                names.ids.insert(id.clone());
                if let Some(name) = name {
                    names.things.entry(key(name)).or_default().insert(id.clone());
                    if predicate == vocab::LABEL {
                        names.labels.entry(id.clone()).or_insert_with(|| name.to_string());
                    }
                }
            }
            if !predicate.starts_with("onto:") {
                names.predicates.entry(key(predicate)).or_insert_with(|| predicate.to_string());
                let known = if r.claim.object.entity().is_some() { &mut names.links } else { &mut names.texts };
                known.insert(predicate.to_string());
            }
        }
        Ok(names)
    }

    /// The thing `name` refers to; `None` for a new one.
    fn thing(&self, name: &str) -> std::result::Result<Option<String>, String> {
        if self.ids.contains(name) {
            return Ok(Some(name.to_string()));
        }
        match self.things.get(&key(name)) {
            Some(ids) if ids.len() > 1 => Err(format!(
                "“{name}” is the name of {} things: {}. Use the id of the one you mean",
                ids.len(),
                ids.iter().cloned().collect::<Vec<_>>().join(", ")
            )),
            Some(ids) => Ok(ids.first().cloned()),
            None => Ok(None),
        }
    }

    fn label(&self, id: &str) -> String {
        self.labels.get(id).cloned().unwrap_or_else(|| id.to_string())
    }

    /// The prefix that ids of things of this type mostly have, such as `concept`.
    fn prefix(&self, kind: &str) -> Option<String> {
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        for (id, _) in self.types_of.iter().filter(|(_, types)| types.contains(kind)) {
            if let Some((prefix, _)) = id.split_once(':') {
                *seen.entry(prefix).or_default() += 1;
            }
        }
        seen.into_iter().max_by_key(|(_, count)| *count).map(|(prefix, _)| prefix.to_string())
    }
}

/// What `rows` would record. Reads only.
pub fn plan(workspace: &Workspace, store: &dyn Store, rows: &[NewFact]) -> Result<Plan> {
    if rows.len() > MAX_ROWS {
        return Err(WorkspaceError::Config(format!("{} rows at once; the limit is {MAX_ROWS}", rows.len())));
    }
    let target_source = workspace.proposal_target()?.0;
    let target = target_source.id.clone();
    let behaviours = Behaviours::load(workspace, store)?;
    let mut names = Names::load(store)?;
    let schema = workspace.schema(store)?;
    let resolver = workspace.resolver(Some(workspace.now()));
    let mut plan = Plan::default();
    let problem = |plan: &mut Plan, row: usize, message: String| plan.problems.push(Problem { row, message });

    // Things first, so that a row can link to one that another row adds.
    let mut subjects: Vec<Option<(String, String, bool, Kind)>> = Vec::new();
    let mut new_things = BTreeSet::new();
    let mut new_kinds = BTreeSet::new();
    for (at, row) in rows.iter().enumerate() {
        let found = (|| {
            let name = row.thing.trim();
            if name.is_empty() || row.says.trim().is_empty() || row.value.trim().is_empty() {
                return Err("needs a thing, what it says, and a value".to_string());
            }
            if [name, &row.says, &row.value, row.kind.as_deref().unwrap_or("")].iter().map(|t| t.len()).sum::<usize>() > MAX_TEXT {
                return Err(format!("is longer than {MAX_TEXT} bytes"));
            }
            if name.chars().any(char::is_control) {
                return Err("has a line break or another control character in its name".to_string());
            }
            let known = names.thing(name)?;
            let mut kind = Kind::find(&names, row.kind.as_deref())?;
            if let Some(id) = known {
                let types = names.types_of.get(&id);
                match (&kind.id, types) {
                    (Some(wanted), Some(types)) if !types.contains(wanted) => {
                        return Err(format!(
                            "says “{}” is a {}, but it is already a {}",
                            names.label(&id),
                            kind.label,
                            types.iter().cloned().collect::<Vec<_>>().join(" and ")
                        ));
                    }
                    (_, Some(_)) => kind = Kind::default(),
                    _ => {}
                }
                let is_new = new_things.contains(&id);
                return Ok((id.clone(), names.label(&id), is_new, kind));
            }
            // Neither a name nor an id the graph has.
            let id = if name.contains(':') && !name.contains(char::is_whitespace) {
                name.to_string()
            } else {
                let slug = slug(name, '-');
                if slug.is_empty() {
                    return Err(format!("“{name}” has no letter or digit to make an id from"));
                }
                let prefix = kind.id.as_deref().and_then(|k| names.prefix(k)).unwrap_or_else(|| match &kind.id {
                    Some(_) => self::slug(&kind.label, '-'),
                    None => "thing".into(),
                });
                format!("{prefix}:{slug}")
            };
            if names.ids.contains(&id) {
                return Err(format!("“{name}” is nearly the same name as “{}” ({id}). Use that name, or one that differs more", names.label(&id)));
            }
            names.ids.insert(id.clone());
            names.things.entry(key(name)).or_default().insert(id.clone());
            names.labels.insert(id.clone(), name.to_string());
            new_things.insert(id.clone());
            Ok((id, name.to_string(), true, kind))
        })();
        match found {
            Ok(subject) => {
                if let Some(kind) = &subject.3.id {
                    names.types_of.entry(subject.0.clone()).or_default().insert(kind.clone());
                    names.types.entry(key(&subject.3.label)).or_insert_with(|| kind.clone());
                    if subject.3.new {
                        new_kinds.insert(kind.clone());
                    }
                }
                subjects.push(Some(subject));
            }
            Err(message) => {
                problem(&mut plan, at + 1, message);
                subjects.push(None);
            }
        }
    }

    let mut new_predicates: BTreeSet<String> = BTreeSet::new();
    let mut seen: BTreeSet<(String, String, String)> = BTreeSet::new();
    for (at, (row, subject)) in rows.iter().zip(subjects).enumerate() {
        let Some((thing, label, new_thing, kind)) = subject else { continue };
        let says = row.says.trim();
        let value = row.value.trim();
        let (predicate, new_predicate) = match reserved(says).map(str::to_string).or_else(|| names.predicates.get(&key(says)).cloned()) {
            Some(known) => (known.clone(), new_predicates.contains(&known)),
            None if says.starts_with("onto:") => {
                problem(&mut plan, at + 1, format!("`{says}` is reserved for how the graph works; edit the pack to change it"));
                continue;
            }
            None => {
                let id = slug(says, '_');
                if id.is_empty() {
                    problem(&mut plan, at + 1, format!("“{says}” has no letter or digit to make a name from"));
                    continue;
                }
                // Written another way, such as `Applies-to` for `applies_to`.
                match names.predicates.get(&id).cloned() {
                    Some(known) => {
                        let new = new_predicates.contains(&known);
                        (known, new)
                    }
                    None => {
                        new_predicates.insert(id.clone());
                        names.predicates.insert(id.clone(), id.clone());
                        names.predicates.insert(key(says), id.clone());
                        (id, true)
                    }
                }
            }
        };
        if let Err(message) = crate::meanings::check_default(&behaviours, target_source, &predicate) {
            problem(&mut plan, at + 1, message);
            continue;
        }
        // A value links to a thing when it is one's id, or its name where this
        // predicate links things, or nothing says yet what it holds.
        let linked = if predicate.starts_with("onto:") {
            Ok(None)
        } else if names.ids.contains(value) {
            Ok(Some(value.to_string()))
        } else if names.links.contains(&predicate) || !names.texts.contains(&predicate) {
            names.thing(value)
        } else {
            Ok(None)
        };
        let linked = match linked {
            Ok(linked) => linked,
            Err(message) => {
                problem(&mut plan, at + 1, message);
                continue;
            }
        };
        if linked.is_none()
            && let Some(range) = names.ranges.get(&predicate)
        {
            problem(
                &mut plan,
                at + 1,
                format!("`{}` links to a {range}, and there is no “{value}” yet. Add it as a thing first, or in another row", compact::predicate(&predicate)),
            );
            continue;
        }
        let object = linked.map(Object::Entity).unwrap_or_else(|| Object::Literal(value.into()));

        let view = resolver.resolve_entity(&thing, &store.records_about(&thing)?, &schema);
        let property = view.property(&predicate);
        let values: Vec<_> = property.map(|p| p.conflict.as_ref().map_or(&p.values, |c| &c.candidates).iter().collect()).unwrap_or_default();
        // One that holds only somewhere, or for a time, is another fact.
        let same = |v: &&teialo_core::Value| v.object == object && v.qualifiers.is_empty() && v.valid.is_open();
        let already_said = values.iter().filter(|v| same(v)).any(|v| v.sources.iter().any(|p| p.source_id == target))
            || !seen.insert((thing.clone(), predicate.clone(), compact::object(&object)));
        let one = schema.cardinality(&predicate, &object) == Cardinality::One;
        let disagrees_with = values.iter().filter(|v| one && !same(v)).map(|v| said(v)).collect();
        let similar = if new_predicate && !plan.facts.iter().any(|f: &PlannedFact| f.predicate == predicate) {
            let request = ProposalRequest {
                subject: thing.clone(),
                predicate: predicate.clone(),
                object: object.clone(),
                qualifiers: Default::default(),
                valid: Default::default(),
                rationale: String::new(),
                evidence: Vec::new(),
            };
            proposals::check_vocabulary(store, &request)?.suggestions
        } else {
            Vec::new()
        };
        plan.facts.push(PlannedFact {
            row: at + 1,
            thing,
            label,
            new_thing,
            new_kind: kind.id.as_ref().is_some_and(|k| new_kinds.contains(k)),
            kind_label: kind.id.is_some().then(|| kind.label.clone()),
            kind: kind.id,
            predicate_label: if new_predicate { says.to_string() } else { compact::predicate(&predicate).to_string() },
            predicate,
            new_predicate,
            similar,
            object,
            disagrees_with,
            already_said,
        });
    }
    plan.problems.sort_by_key(|p| p.row);
    Ok(plan)
}

/// `the shop (region: EU) from 2020-01-01 [repo reviewed]`
fn said(value: &teialo_core::Value) -> String {
    let bound = |word: &str, at: &Option<String>| at.as_ref().map(|at| format!(" {word} {at}")).unwrap_or_default();
    let (from, until) = (bound("from", &value.valid.from), bound("until", &value.valid.until));
    format!("{}{}{from}{until} {}", compact::object(&value.object), compact::qualifiers(value), compact::sources(value))
}

#[derive(Default)]
struct Kind {
    id: Option<String>,
    label: String,
    new: bool,
}

impl Kind {
    fn find(names: &Names, kind: Option<&str>) -> std::result::Result<Self, String> {
        let Some(kind) = kind.map(str::trim).filter(|k| !k.is_empty()) else { return Ok(Self::default()) };
        if let Some(id) = names.types.get(&key(kind)) {
            return Ok(Self { id: Some(id.clone()), label: kind.to_string(), new: false });
        }
        let id = type_id(kind);
        if kind.starts_with("onto:") || id.is_empty() {
            return Err(format!("“{kind}” cannot be a kind of thing"));
        }
        let known = names.types.get(&key(&id));
        Ok(Self { new: known.is_none(), id: Some(known.cloned().unwrap_or(id)), label: kind.to_string() })
    }
}

/// Write `rows` as `by`'s facts and sync the pack. Refused, with the first
/// problem, if [`plan`] finds any.
pub fn write(workspace: &Workspace, store: &mut dyn Store, rows: &[NewFact], by: &str) -> Result<Plan> {
    let plan = plan(workspace, store, rows)?;
    if let Some(first) = plan.problems.first() {
        let more = if plan.problems.len() > 1 { format!(" (and {} more)", plan.problems.len() - 1) } else { String::new() };
        return Err(WorkspaceError::Config(format!("row {} {}{more}. Nothing was added", first.row, first.message)));
    }
    if by.trim().is_empty() {
        return Err(WorkspaceError::Config("added facts must name who adds them".into()));
    }
    if plan.new_facts() == 0 {
        return Ok(plan);
    }
    change(workspace, store, |file| {
        // Two values for one thing under a new predicate: it can have many.
        let mut values: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        for f in plan.facts.iter().filter(|f| f.new_predicate && !f.already_said) {
            *values.entry((&f.predicate, &f.thing)).or_default() += 1;
        }
        for f in plan.facts.iter().filter(|f| !f.already_said) {
            if f.new_predicate && !file.predicates.iter().any(|p| p.id == f.predicate) {
                let many = values.iter().any(|((p, _), count)| *p == f.predicate && *count > 1);
                file.predicates.push(PredicateDef {
                    id: f.predicate.clone(),
                    label: Some(f.predicate_label.clone()),
                    cardinality: many.then_some(Cardinality::Many),
                    ..Default::default()
                });
            }
            if let Some(kind) = f.kind.as_ref().filter(|_| f.new_kind)
                && !file.types.iter().any(|t| t.id == *kind)
            {
                file.types.push(TypeDef { id: kind.clone(), label: f.kind_label.clone(), ..Default::default() });
            }
            if (f.new_thing || f.kind.is_some()) && !file.entities.iter().any(|e| e.id == f.thing) {
                file.entities.push(EntityDef {
                    id: f.thing.clone(),
                    types: None,
                    label: (f.new_thing && f.label != f.thing).then(|| f.label.clone()),
                    definition: None,
                    aliases: Vec::new(),
                    properties: BTreeMap::new(),
                    relations: Vec::new(),
                    authority: None,
                    rationale: None,
                });
            }
            if let (Some(kind), Some(entity)) = (&f.kind, file.entities.iter_mut().find(|e| e.id == f.thing)) {
                entity.types.get_or_insert_with(|| OneOrMany::One(kind.clone()));
            }
            file.claims.push(ClaimDef {
                subject: f.thing.clone(),
                predicate: f.predicate.clone(),
                object: f.object.clone(),
                qualifiers: Default::default(),
                valid: Default::default(),
                authority: None,
                rationale: None,
                attributed_to: Some(by.trim().to_string()),
                proposal: None,
                accepted_at: None,
                evidence: Vec::new(),
            });
        }
        Ok(())
    })?;
    Ok(plan)
}

/// Take back a fact that [`write()`] added. A thing it leaves with nothing said
/// about it goes too, if it was added the same way.
pub fn remove(workspace: &Workspace, store: &mut dyn Store, subject: &str, predicate: &str, object: &Object) -> Result<()> {
    change(workspace, store, |file| {
        let before = file.claims.len();
        file.claims.retain(|c| !(c.subject == subject && c.predicate == predicate && c.object == *object));
        if file.claims.len() == before {
            return Err(WorkspaceError::Config(format!("that fact about `{subject}` is not in {FILE}, so it can only be changed where it comes from")));
        }
        let points_here = |c: &ClaimDef| c.object.entity() == Some(subject);
        if !file.claims.iter().any(|c| c.subject == subject || points_here(c)) {
            file.entities.retain(|e| e.id != subject);
        }
        Ok(())
    })
}

/// Edit [`FILE`] and sync the pack. If the pack does not sync, the file is put
/// back as it was.
fn change(workspace: &Workspace, store: &mut dyn Store, edit: impl FnOnce(&mut PackFile) -> Result<()>) -> Result<()> {
    let (target, dir) = workspace.proposal_target()?;
    let path = dir.join(FILE);
    let before = path.exists().then(|| std::fs::read(&path)).transpose()?;
    let mut file = pack::read_file(&path)?;
    edit(&mut file)?;
    pack::write_file(&path, ABOUT, &file)?;
    let synced = workspace.sync(store, &SyncOptions { locked: false, only: Some(vec![target.id.clone()]) });
    let failed = match synced {
        Ok(reports) => reports.into_iter().find_map(|r| match r.outcome {
            SyncOutcome::Failed { error, .. } => Some(WorkspaceError::Config(format!("{error}. Nothing was changed"))),
            SyncOutcome::Synced { .. } => None,
        }),
        Err(error) => Some(error),
    };
    let Some(error) = failed else { return Ok(()) };
    match before {
        Some(body) => pack::replace(&path, &body)?,
        None => std::fs::remove_file(&path)?,
    }
    Err(error)
}
