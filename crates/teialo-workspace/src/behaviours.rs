//! What a pack says its types are for.
//!
//! The code knows no domain. A pack gives a type a behaviour (one
//! `onto:behaviour` claim about the type), and the answers follow it:
//!
//! - a **section**: where the digest and the wiki list the type's entities;
//! - **always on**: its entities come with every answer, unless a
//!   relationship ties them to particular entities (a team's standards);
//! - a **lifecycle**: its entities are open or closed and affect others for a
//!   time, so current answers list only the open ones (known issues);
//! - a **glossary**: its entities are the terms the overview lists;
//! - **meanings**: its entities can be words that teams count differently,
//!   each meaning an entity of its own (see [`crate::meanings`]);
//! - **links**: its entities hold terms that can be linked to those of others
//!   (see [`crate::links`]);
//! - **tables**: its entities are tables with columns and keys, which a data
//!   contract can describe (see [`crate::odcs`]).
//!
//! ```yaml
//! behaviours:
//!   - section: Standards and decisions
//!     types: [ModellingStandard, Decision]
//!     order: 30
//!     always_on: { unless: applies_to, except: [concept:any-model], replaced_by: refines }
//! ```
//!
//! Types that share a section's title share the section. A behaviour is a
//! claim like any other: any source can state it, and the source priority
//! settles a disagreement.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use teialo_core::vocab;
use teialo_store::Store;

use crate::workspace::{Result, Workspace};

fn default_order() -> i64 {
    100
}

fn default_status() -> String {
    "status".into()
}

fn default_open() -> String {
    "open".into()
}

/// One type's behaviour, as the value of its `onto:behaviour` claim.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Behaviour {
    /// The section's title, e.g. `Concepts`.
    pub section: String,
    /// The wiki folder; by default made from the title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// Where the section stands among the others, lowest first.
    #[serde(default = "default_order")]
    pub order: i64,
    /// Entities whose id starts with one of these are in the section too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<String>,
    /// The section for parts of entities (`<entity>#<part>`), e.g. columns.
    /// The wiki lists parts on their entity's page under this title.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub parts: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glossary: Option<Glossary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub always_on: Option<AlwaysOn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<Lifecycle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meanings: Option<MeaningOf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<LinkedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tables: Option<Tables>,
}

/// What a pack calls what a data contract says of a table. A pack names those
/// it has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tables {
    /// From a table to each of its columns.
    pub columns: String,
    /// The type of a column.
    pub column_type: String,
    /// A column's type in the database.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_type: Option<String>,
    /// Table, view and so on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The full name to query the table by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation: Option<String>,
    /// What one row is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// The names of the columns that identify a row, as a list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_key: Option<String>,
    /// To another table, with `from_columns` and `to_columns`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub references: Option<String>,
    /// From a table or column to the term it stands for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stands_for: Option<String>,
}

/// The relationships that link a term of one glossary to one of another. A pack
/// names those it has.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedBy {
    /// From a term to the glossary that holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terms_in: Option<String>,
    /// To a term that means exactly the same. Carries over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close: Option<String>,
    /// To a broader term.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broader: Option<String>,
    /// To a narrower term.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrower: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related: Option<String>,
}

/// The relationships that say one word has several meanings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeaningOf {
    /// From a meaning to the shared word.
    pub of: String,
    /// From what counts or measures something to the meaning it counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counted_by: Option<String>,
    /// From the word to the meaning it has for a team that has not chosen;
    /// used only from a source of the central layer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

/// The terms people use: the overview lists them with their aliases.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Glossary {
    /// A relationship from what stands for a term to the term; the overview
    /// lists those with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub represented_by: Option<String>,
}

/// Listed with every answer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlwaysOn {
    /// A relationship that ties an entity to particular others. One that has
    /// it is reached through them, and is not listed everywhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unless: Option<String>,
    /// Targets of `unless` that mean "everything".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub except: Vec<String>,
    /// A relationship from a narrower entity to the one it replaces; only the
    /// narrower one is listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced_by: Option<String>,
}

/// Open or closed, and affecting other entities for a time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lifecycle {
    /// The relationship to what is affected. Its `valid` range is when.
    pub targets: String,
    /// The predicate that holds the state.
    #[serde(default = "default_status")]
    pub status: String,
    /// States that are over: left out of current answers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed: Vec<String>,
    /// The state of one that states none.
    #[serde(default = "default_open")]
    pub open: String,
    /// How to write a state, where it is not written as stored.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub words: BTreeMap<String, String>,
    /// Predicates shown with the state, e.g. `since`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
    /// Predicates shown after the definition, e.g. `workaround`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// A section, with the types in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: String,
    pub dir: String,
    pub order: i64,
    pub types: BTreeSet<String>,
    pub ids: Vec<String>,
    pub parts: bool,
    pub glossary: Option<Glossary>,
    pub always_on: Option<AlwaysOn>,
    pub lifecycle: Option<Lifecycle>,
    pub meanings: Option<MeaningOf>,
    pub links: Option<LinkedBy>,
    /// The type whose entities are tables, and what is said of them.
    pub tables: Option<(String, Tables)>,
}

impl Section {
    fn has(&self, types: &[&str]) -> bool {
        types.iter().any(|t| self.types.contains(*t))
    }

    /// Which of two matching sections an entity is in: one with a lifecycle
    /// first, then one that is always on, then the lower order.
    fn precedence(&self) -> (bool, bool, i64, &str) {
        (self.lifecycle.is_none(), self.always_on.is_none(), self.order, &self.title)
    }
}

/// Where the digest and the wiki put an entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Place {
    /// Index into [`Behaviours::sections`].
    Section(usize),
    /// In no declared section.
    Other,
}

/// Title and folder of the section for entities in no declared section.
pub const OTHER: (&str, &str) = ("Other", "other");
/// The title for parts where no section is declared for them.
pub const PARTS: &str = "Parts";

/// Every behaviour the graph's sources state, by section.
#[derive(Clone, Debug, Default)]
pub struct Behaviours {
    /// By order, then title.
    sections: Vec<Section>,
    /// Predicates whose value is part of a summary, by id.
    summary: Vec<String>,
}

/// Whether `view` is part of the schema and not something the schema
/// describes: a type or a predicate, declared as one or given a behaviour.
pub fn is_schema_entry(view: &teialo_core::EntityView) -> bool {
    view.entities(vocab::TYPE).iter().any(|t| *t == vocab::TYPE_TYPE || *t == vocab::PREDICATE_TYPE)
        || view.property(vocab::BEHAVIOUR).is_some()
        || view.property(vocab::SUMMARY).is_some()
        || view.property(vocab::MAPS_TO).is_some()
}

pub(crate) fn slug(title: &str) -> String {
    let dashed: String = title.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let parts: Vec<&str> = dashed.split('-').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() { "section".into() } else { parts.join("-") }
}

impl Behaviours {
    /// The behaviours as resolved now. One that is not an object of the
    /// documented shape, or that its sources dispute, is not used.
    pub fn load(workspace: &Workspace, store: &dyn Store) -> Result<Self> {
        let mut types: Vec<String> = store.records_with_predicate(vocab::BEHAVIOUR)?.into_iter().map(|r| r.claim.subject).collect();
        types.sort();
        types.dedup();
        let schema = workspace.schema(store)?;
        let resolver = workspace.resolver(Some(workspace.now()));
        let mut sections: Vec<Section> = Vec::new();
        for id in types {
            let view = resolver.resolve_entity(&id, &store.records_about(&id)?, &schema);
            let Some(value) = view.property(vocab::BEHAVIOUR).and_then(|p| p.values.first()) else { continue };
            let teialo_core::Object::Literal(json) = &value.object else { continue };
            let Ok(behaviour) = serde_json::from_value::<Behaviour>(json.clone()) else { continue };
            match sections.iter_mut().find(|s| s.title == behaviour.section) {
                Some(section) => {
                    section.tables = section.tables.take().or(behaviour.tables.map(|t| (id.clone(), t)));
                    section.types.insert(id);
                    section.order = section.order.min(behaviour.order);
                    section.ids.extend(behaviour.ids.into_iter().filter(|p| !section.ids.contains(p)).collect::<Vec<_>>());
                    section.parts |= behaviour.parts;
                    section.glossary = section.glossary.take().or(behaviour.glossary);
                    section.always_on = section.always_on.take().or(behaviour.always_on);
                    section.lifecycle = section.lifecycle.take().or(behaviour.lifecycle);
                    section.meanings = section.meanings.take().or(behaviour.meanings);
                    section.links = section.links.take().or(behaviour.links);
                }
                None => sections.push(Section {
                    // One folder inside the wiki, whatever the claim says: a
                    // name is made from it as from a title.
                    dir: slug(behaviour.dir.as_deref().unwrap_or(&behaviour.section)),
                    title: behaviour.section,
                    order: behaviour.order,
                    tables: behaviour.tables.map(|t| (id.clone(), t)),
                    types: BTreeSet::from([id]),
                    ids: behaviour.ids,
                    parts: behaviour.parts,
                    glossary: behaviour.glossary,
                    always_on: behaviour.always_on,
                    lifecycle: behaviour.lifecycle,
                    meanings: behaviour.meanings,
                    links: behaviour.links,
                }),
            }
        }
        sections.sort_by(|a, b| (a.order, &a.title).cmp(&(b.order, &b.title)));
        // Resolved like any value: the source priority settles a disagreement,
        // and one that has ended or is only proposed does not count.
        let mut summary: Vec<String> = store.records_with_predicate(vocab::SUMMARY)?.into_iter().map(|r| r.claim.subject).collect();
        summary.sort();
        summary.dedup();
        let mut marked = Vec::new();
        for id in summary {
            let view = resolver.resolve_entity(&id, &store.records_about(&id)?, &schema);
            if view.property(vocab::SUMMARY).and_then(|p| p.values.first()).is_some_and(|v| v.object == teialo_core::Object::Literal(true.into())) {
                marked.push(id);
            }
        }
        let summary = marked;
        Ok(Self { sections, summary })
    }

    /// The sections, by order and then title.
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    pub fn section(&self, place: Place) -> Option<&Section> {
        match place {
            Place::Section(at) => self.sections.get(at),
            Place::Other => None,
        }
    }

    pub fn title(&self, place: Place) -> &str {
        self.section(place).map_or(OTHER.0, |s| &s.title)
    }

    pub fn dir(&self, place: Place) -> &str {
        self.section(place).map_or(OTHER.1, |s| &s.dir)
    }

    /// Where an entity with this id and these types goes. With `pages`, as
    /// the wiki sees it: a part has no page, so the section for parts takes
    /// nothing.
    pub fn place(&self, id: &str, types: &[&str], pages: bool) -> Place {
        self.sections
            .iter()
            .enumerate()
            .filter(|(_, s)| !(pages && s.parts))
            .filter(|(_, s)| s.has(types) || (s.parts && vocab::whole(id).is_some()) || s.ids.iter().any(|prefix| id.starts_with(prefix.as_str())))
            .min_by_key(|(_, s)| s.precedence())
            .map_or(Place::Other, |(at, _)| Place::Section(at))
    }

    /// Every place, in the order the wiki lists them: the sections, then the rest.
    pub fn places(&self) -> Vec<Place> {
        (0..self.sections.len()).map(Place::Section).chain([Place::Other]).collect()
    }

    /// The order in which the digest fills its sections, most useful first:
    /// what has a lifecycle, what is always on, the others as ordered, parts,
    /// and the rest.
    pub fn digest_rank(&self, place: Place) -> (u8, usize) {
        match place {
            Place::Section(at) => {
                let section = &self.sections[at];
                let rank = match section {
                    s if s.lifecycle.is_some() => 0,
                    s if s.always_on.is_some() => 1,
                    s if s.parts => 3,
                    _ => 2,
                };
                (rank, at)
            }
            Place::Other => (4, 0),
        }
    }

    /// The sections whose entities have a lifecycle.
    pub fn lifecycles(&self) -> impl Iterator<Item = (&Section, &Lifecycle)> {
        self.sections.iter().filter_map(|s| s.lifecycle.as_ref().map(|l| (s, l)))
    }

    /// Whether `predicate` is a lifecycle's relationship to what it affects.
    pub fn targets(&self, predicate: &str) -> bool {
        self.lifecycles().any(|(_, l)| l.targets == predicate)
    }

    /// Whether an entity of these types has the lifecycle of the section at
    /// `at`: it is of one of the section's types, or of no type that has
    /// another lifecycle (so one that only has the relationship counts).
    pub fn lifecycle_is(&self, at: usize, types: &[&str]) -> bool {
        self.sections[at].has(types) || !self.sections.iter().enumerate().any(|(other, s)| other != at && s.lifecycle.is_some() && s.has(types))
    }

    /// Whether an entity of these types has a lifecycle.
    pub fn has_lifecycle(&self, types: &[&str]) -> bool {
        self.lifecycles().any(|(s, _)| s.has(types))
    }

    /// The sections whose entities come with every answer.
    pub fn always_on(&self) -> impl Iterator<Item = (&Section, &AlwaysOn)> {
        self.sections.iter().filter_map(|s| s.always_on.as_ref().map(|a| (s, a)))
    }

    /// The relationships that give a word several meanings.
    pub fn meanings(&self) -> impl Iterator<Item = &MeaningOf> {
        self.sections.iter().filter_map(|s| s.meanings.as_ref())
    }

    /// The relationships that link the terms of different glossaries.
    pub fn links(&self) -> impl Iterator<Item = &LinkedBy> {
        self.sections.iter().filter_map(|s| s.links.as_ref())
    }

    /// The type whose entities are tables, and what the pack calls what is
    /// said of them.
    pub fn tables(&self) -> Option<&(String, Tables)> {
        self.sections.iter().find_map(|s| s.tables.as_ref())
    }

    /// The glossary an entity of these types is a term of, if any.
    pub fn glossary(&self, types: &[&str]) -> Option<&Glossary> {
        self.sections.iter().filter(|s| s.has(types)).find_map(|s| s.glossary.as_ref())
    }

    /// The title for parts of entities.
    pub fn parts_title(&self) -> &str {
        self.sections.iter().find(|s| s.parts).map_or(PARTS, |s| &s.title)
    }

    /// Predicates whose value is part of an entity's one-line summary.
    pub fn summary(&self) -> &[String] {
        &self.summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_made_from_the_title() {
        assert_eq!(slug("Known issues"), "known-issues");
        assert_eq!(slug("Risks & incidents"), "risks-incidents");
        assert_eq!(slug("…"), "section");
        // A folder a pack names is one name inside the wiki, never a path out of it.
        assert_eq!(slug("../../etc"), "etc");
        assert_eq!(slug("/tmp/known-issues"), "tmp-known-issues");
    }

    #[test]
    fn a_behaviour_says_only_what_differs_from_the_defaults() {
        let behaviour: Behaviour = serde_json::from_value(serde_json::json!({"section": "Risks", "lifecycle": {"targets": "threatens"}})).unwrap();
        let lifecycle = behaviour.lifecycle.clone().unwrap();
        assert_eq!((behaviour.order, lifecycle.status.as_str(), lifecycle.open.as_str()), (100, "status", "open"));
        assert_eq!(
            serde_json::to_value(&behaviour).unwrap(),
            serde_json::json!({"section": "Risks", "order": 100, "lifecycle": {"targets": "threatens", "status": "status", "open": "open"}})
        );
        assert!(serde_json::from_value::<Behaviour>(serde_json::json!({"section": "Risks", "colour": "red"})).is_err());
    }
}
