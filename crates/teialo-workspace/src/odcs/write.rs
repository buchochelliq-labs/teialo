//! A start on a data contract, for a person to finish.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use serde::Serialize;
use serde_json::Value;
use teialo_core::digest::hex_sha256;
use teialo_core::{Authority, ConflictStatus, EntityView, vocab};
use teialo_store::Store;

use super::{CARDINALITY, ID, LeftOut, OdcsReport, VERSION, logical_type};
use crate::behaviours::{Behaviours, Tables};
use crate::compact;
use crate::export::{self, ExportRequest, Mappings};
use crate::workspace::{Result, Workspace, WorkspaceError};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Contract {
    api_version: String,
    kind: &'static str,
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    version: &'static str,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<Purpose>,
    #[serde(skip_serializing_if = "Option::is_none")]
    team: Option<Team>,
    schema: Vec<Element>,
}

#[derive(Serialize)]
struct Purpose {
    purpose: String,
}

#[derive(Serialize)]
struct Team {
    name: String,
}

/// A table or a column.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Element {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    physical_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    logical_type: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    physical_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    synonyms: Vec<Synonym>,
    #[serde(skip_serializing_if = "Option::is_none")]
    data_granularity_description: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    primary_key: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    primary_key_position: Option<usize>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    unique: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    authoritative_definitions: Vec<Definition>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    custom_properties: Vec<Custom>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    relationships: Vec<Relationship>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    properties: Vec<Element>,
}

#[derive(Serialize)]
struct Synonym {
    synonym: String,
}

#[derive(Serialize)]
struct Definition {
    url: String,
    r#type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

#[derive(Serialize)]
struct Custom {
    property: &'static str,
    value: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Relationship {
    r#type: &'static str,
    from: Ends,
    to: Ends,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    custom_properties: Vec<Custom>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Ends {
    One(String),
    Several(Vec<String>),
}

/// Write what is known of the tables `about` names, or of all: a table, or
/// what tables are part of, by id or name.
pub(crate) fn contract(workspace: &Workspace, store: &dyn Store, request: &ExportRequest, about: &[String], out: &mut dyn Write) -> Result<OdcsReport> {
    let behaviours = Behaviours::load(workspace, store)?;
    let Some((table_type, words)) = behaviours.tables() else {
        return Err(WorkspaceError::Config(
            "no pack here says what a table is, so there is nothing to write a data contract about (the data-modelling and catalog-glossary packs do)".into(),
        ));
    };
    let mut views = Views::load(workspace, store, request)?;
    let tables: BTreeSet<String> = views.all.iter().filter(|(_, v)| v.entities(vocab::TYPE).contains(&table_type.as_str())).map(|(id, _)| id.clone()).collect();
    let mappings = Mappings::load(workspace, store)?;
    let part_of: Vec<&String> =
        mappings.terms.iter().filter(|(_, term)| export::expand(term) == "http://purl.org/dc/terms/isPartOf").map(|(id, _)| id).collect();

    let mut wanted: BTreeSet<String> = if about.is_empty() { tables.clone() } else { BTreeSet::new() };
    let mut subjects: BTreeSet<String> = BTreeSet::new();
    for asked in about {
        let holds = |whole: &str| -> Vec<String> {
            let inside = |id: &&String| part_of.iter().any(|p| views.all[*id].entities(p).contains(&whole));
            tables.iter().filter(|id| *id == whole || inside(id)).cloned().collect()
        };
        let named = |(id, view): &(&String, &EntityView)| *id == asked || view.text(vocab::LABEL).is_some_and(|label| label.eq_ignore_ascii_case(asked));
        let mut found: Vec<(&String, Vec<String>)> =
            views.all.iter().filter(named).map(|(id, _)| (id, holds(id))).filter(|(_, held)| !held.is_empty()).collect();
        if found.iter().any(|(id, _)| *id == asked) {
            found.retain(|(id, _)| *id == asked);
        }
        match &found[..] {
            [] => return Err(WorkspaceError::Config(format!("`{asked}` is no table here, nor something tables are part of"))),
            [(id, held)] => {
                subjects.insert(id.to_string());
                wanted.extend(held.iter().cloned());
            }
            several => {
                let ids: Vec<String> = several.iter().map(|(id, _)| format!("`{id}`")).collect();
                return Err(WorkspaceError::Config(format!("`{asked}` can be {}: give the id", ids.join(" or "))));
            }
        }
    }

    let mut writer = Writer { words, wanted: &wanted, names: BTreeMap::new(), report: OdcsReport::default() };
    for id in &wanted {
        writer.names.insert(id.clone(), Names::new(&views, id, &words.columns));
    }
    let mut seen = BTreeMap::<String, usize>::new();
    writer.names.values().for_each(|names| *seen.entry(names.name.clone()).or_default() += 1);
    writer.names.values_mut().for_each(|names| names.by_id |= seen[&names.name] > 1);
    let mut seen = BTreeMap::<String, usize>::new();
    writer.names.values().for_each(|names| *seen.entry(names.stable.clone()).or_default() += 1);
    writer.names.iter_mut().filter(|(_, names)| seen[&names.stable] > 1).for_each(|(id, names)| names.stable = told_apart(id));

    // A contract names one team, so only one that every table here has.
    let owned: Vec<&str> = wanted.iter().filter_map(|id| views.all[id].text(words.owner.as_deref()?)).collect();
    let owner = owned.first().filter(|first| owned.len() == wanted.len() && owned.iter().all(|other| other == *first)).map(|name| name.to_string());
    if let (Some(word), None, false) = (&words.owner, &owner, owned.is_empty()) {
        writer.report.not_described.insert(word.clone(), owned.len());
    }
    let schema: Vec<Element> = wanted.iter().map(|id| writer.table(&views, id)).collect();
    let mut report = writer.report;
    report.tables = schema.len();
    let read: BTreeSet<String> =
        wanted.iter().cloned().chain(wanted.iter().flat_map(|id| views.all[id].entities(&words.columns)).map(str::to_string)).collect();
    (report.proposals, report.not_now) = views.passed_over(&read);

    let subject = if let [one] = subjects.iter().collect::<Vec<_>>()[..] { views.all.remove(one) } else { None };
    let id = match (&subject, about.is_empty()) {
        (Some(view), _) => export::iri(&views.base, &view.id),
        (None, true) => format!("{}export/contract", views.base),
        (None, false) => format!("{}export/contract/{}", views.base, &hex_sha256(wanted.iter().cloned().collect::<Vec<_>>().join("\n").as_bytes())[..12]),
    };
    let whole = subject.as_ref().filter(|view| !tables.contains(&view.id));
    let contract = Contract {
        api_version: format!("v{}.{}.{}", VERSION.0, VERSION.1, VERSION.2),
        kind: "DataContract",
        id,
        name: subject.as_ref().and_then(|v| v.text(vocab::LABEL)).or(workspace.config.team.name.as_deref()).map(str::to_string),
        version: "0.1.0",
        status: "draft",
        description: whole.and_then(|v| v.text(vocab::DEFINITION)).map(|text| Purpose { purpose: text.into() }),
        team: owner.map(|name| Team { name }),
        schema,
    };
    if contract.team.is_none() {
        report.to_finish.push("who answers for the data (`team`)".into());
    }
    if contract.description.is_none() {
        report.to_finish.push("what the data is for (`description`)".into());
    }
    report.to_finish.push("where it is (`servers`)".into());
    report.to_finish.push("the quality and service you promise (`quality`, `slaProperties`)".into());

    writeln!(out, "# A start on a data contract in ODCS {}.{}.{}, from what Teialo knows. It is not finished.", VERSION.0, VERSION.1, VERSION.2)?;
    writeln!(out, "# Still to add by a person:")?;
    for todo in &report.to_finish {
        writeln!(out, "# - {todo}")?;
    }
    writeln!(out, "# Then set `version`, and `status` to active.")?;
    let text = serde_norway::to_string(&contract).map_err(|e| WorkspaceError::Config(format!("the contract could not be written as YAML: {e}")))?;
    write!(out, "{text}")?;
    Ok(report)
}

/// Everything as answered now, from the sources asked for.
struct Views<'a> {
    base: String,
    all: BTreeMap<String, EntityView>,
    sources: BTreeSet<String>,
    now: String,
    store: &'a dyn Store,
}

impl<'a> Views<'a> {
    fn load(workspace: &Workspace, store: &'a dyn Store, request: &ExportRequest) -> Result<Self> {
        let sources: BTreeSet<String> = export::sources(store, request)?.into_iter().map(|s| s.source_id).collect();
        let now = workspace.now();
        let (schema, resolver) = (workspace.schema(store)?, workspace.resolver(Some(now.clone())));
        let mut all = BTreeMap::new();
        for id in store.subjects()? {
            let mut records = store.records_about(&id)?;
            records.retain(|r| sources.contains(&r.provenance.source_id));
            all.insert(id.clone(), resolver.resolve_entity(&id, &records, &schema));
        }
        Ok(Self { base: export::base(workspace, request)?, all, sources, now, store })
    }

    /// How many facts about `ids` are only proposed, and how many do not hold now.
    fn passed_over(&self, ids: &BTreeSet<String>) -> (usize, usize) {
        let records = ids.iter().filter_map(|id| self.store.records_about(id).ok()).flatten().filter(|r| self.sources.contains(&r.provenance.source_id));
        records.fold((0, 0), |(proposals, not_now), r| {
            let proposed = r.provenance.authority == Authority::Proposed;
            (proposals + usize::from(proposed), not_now + usize::from(!proposed && !r.claim.valid.holds_at(&self.now)))
        })
    }
}

struct Writer<'a> {
    words: &'a Tables,
    wanted: &'a BTreeSet<String>,
    /// What each table is called in the contract.
    names: BTreeMap<String, Names>,
    report: OdcsReport,
}

/// What a table and its columns are called in the contract.
struct Names {
    /// The table's id here, as an id in the contract.
    stable: String,
    name: String,
    columns: Vec<String>,
    /// Whether references go by id, as one by name would be unclear, or not be
    /// one: the standard allows letters, digits, `_` and `-` in those.
    by_id: bool,
}

/// `text` as an id in a contract, which cannot hold these.
fn stable(text: &str) -> String {
    text.chars().map(|c| if c.is_whitespace() || ".#/\\@!%&^".contains(c) { '-' } else { c }).collect()
}

/// An id for one of several that would have the same, such as `a.b` and `a b`.
/// It does not depend on what else is in the contract.
fn told_apart(text: &str) -> String {
    format!("{}-{}", stable(text), &hex_sha256(text.as_bytes())[..8])
}

impl Names {
    fn new(views: &Views, id: &str, has_column: &str) -> Self {
        let view = &views.all[id];
        let name = view.text(vocab::LABEL).unwrap_or(id).to_string();
        let columns: Vec<String> = view.entities(has_column).into_iter().map(|c| column_name(views.all.get(c), id, c)).collect();
        let plain = |part: &str| {
            part.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        };
        let by_id = !columns.iter().chain([&name]).all(|name| name.split('.').all(plain));
        Self { stable: stable(id), name, columns, by_id }
    }

    fn id(&self) -> Option<String> {
        self.by_id.then(|| self.stable.clone())
    }

    fn column_id(&self, at: usize) -> Option<String> {
        let own = |at: usize| stable(&self.columns[at]);
        let shared = (0..self.columns.len()).any(|other| other != at && own(other) == own(at));
        self.by_id.then(|| if shared { told_apart(&self.columns[at]) } else { own(at) })
    }

    /// How a relationship names the column.
    fn reference(&self, column: &str) -> Option<String> {
        let at = self.columns.iter().position(|known| known.eq_ignore_ascii_case(column))?;
        Some(match self.column_id(at) {
            Some(id) => format!("schema/{}/properties/{id}", self.stable),
            None => format!("{}.{}", self.name, self.columns[at]),
        })
    }
}

/// The name of a column in its table.
fn column_name(view: Option<&EntityView>, table: &str, id: &str) -> String {
    let own = id.strip_prefix(table).and_then(|rest| rest.strip_prefix('#'));
    own.or_else(|| view.and_then(|v| v.text(vocab::LABEL))).unwrap_or(id).to_string()
}

impl Writer<'_> {
    fn table(&mut self, views: &Views, id: &str) -> Element {
        let view = &views.all[id];
        let words = self.words;
        let mut out = self.element(views, view, self.names[id].name.clone());
        out.id = self.names[id].id();
        let text = |word: &Option<String>| view.text(word.as_deref()?).map(str::to_string);
        out.physical_name = text(&words.relation);
        out.physical_type = text(&words.kind);
        out.data_granularity_description = text(&words.grain);
        out.custom_properties.push(Custom { property: ID, value: id.into() });

        let keys = |word: &Option<String>| -> Vec<Vec<String>> {
            let values = word.as_deref().and_then(|word| view.property(word)).map(|p| p.values.as_slice()).unwrap_or_default();
            let columns = |v: &teialo_core::Value| match &v.object {
                teialo_core::Object::Literal(Value::Array(names)) => names.iter().map(|n| n.as_str().map(str::to_string)).collect(),
                teialo_core::Object::Literal(Value::String(name)) => Some(vec![name.clone()]),
                _ => None,
            };
            values.iter().filter_map(columns).collect()
        };
        let mut primary = keys(&words.primary_key).into_iter().next().unwrap_or_default();
        // Some of its columns alone would be another key.
        if primary.iter().any(|c| !self.names[id].columns.iter().any(|known| known.eq_ignore_ascii_case(c))) {
            primary.clear();
            *self.report.not_described.entry(words.primary_key.clone().unwrap_or_default()).or_default() += 1;
        }
        let unique = keys(&words.unique_key);
        // The standard can mark one column as unique, not several together, nor
        // one that is not there.
        let known = |c: &String| self.names[id].columns.iter().any(|known| known.eq_ignore_ascii_case(c));
        let unmarked = unique.iter().filter(|columns| columns.len() != 1 || !known(&columns[0])).count();
        if let (Some(word), true) = (&words.unique_key, unmarked > 0) {
            *self.report.not_described.entry(word.clone()).or_default() += unmarked;
        }
        for (at, column) in view.entities(&words.columns).into_iter().enumerate() {
            let known = views.all.get(column);
            let name = self.names[id].columns[at].clone();
            let mut element = match known {
                Some(view) => self.element(views, view, name.clone()),
                None => Element { name: name.clone(), ..Element::default() },
            };
            if let Some(given) = words.data_type.as_deref().and_then(|word| known?.text(word)) {
                // These two need more than their name, for a person to add.
                element.logical_type = logical_type(given).filter(|logical| !["map", "vector"].contains(logical));
                element.physical_type = Some(given.to_string());
            }
            element.id = self.names[id].column_id(at);
            let is = |other: &String| other.eq_ignore_ascii_case(&name);
            element.primary_key_position = primary.iter().position(is).map(|at| at + 1);
            element.primary_key = element.primary_key_position.is_some();
            element.unique = unique.iter().any(|columns| columns.len() == 1 && is(&columns[0]));
            if column != format!("{id}#{name}") {
                element.custom_properties.push(Custom { property: ID, value: column.into() });
            }
            out.properties.push(element);
        }
        self.report.columns += out.properties.len();
        out.relationships = self.relationships(view);
        out
    }

    /// What a table and a column both have, and what neither has a place for.
    fn element(&mut self, views: &Views, view: &EntityView, name: String) -> Element {
        let words = self.words;
        let placed: Vec<&str> = [Some(&words.columns), words.data_type.as_ref(), words.kind.as_ref(), words.relation.as_ref(), words.grain.as_ref()]
            .into_iter()
            .chain([words.owner.as_ref(), words.primary_key.as_ref(), words.unique_key.as_ref(), words.references.as_ref(), words.stands_for.as_ref()])
            .flatten()
            .map(String::as_str)
            .chain([vocab::TYPE, vocab::LABEL, vocab::ALIAS, vocab::DEFINITION])
            .collect();
        for property in &view.properties {
            if let Some(conflict) = &property.conflict {
                let resolved = conflict.status != ConflictStatus::Unresolved;
                self.report.conflicts.push(LeftOut {
                    id: view.id.clone(),
                    predicate: property.predicate.clone(),
                    written: property.values.first().filter(|_| resolved).map(|v| compact::object(&v.object)),
                    left_out: conflict.candidates.iter().filter(|c| !property.values.contains(c)).map(|c| compact::object(&c.object)).collect(),
                });
            }
            if !placed.contains(&property.predicate.as_str()) && !property.values.is_empty() {
                *self.report.not_described.entry(property.predicate.clone()).or_default() += property.values.len();
            }
        }
        let texts = |predicate: &str| -> Vec<String> {
            let values = view.property(predicate).map(|p| p.values.as_slice()).unwrap_or_default();
            values.iter().filter_map(|v| v.object.as_text()).map(str::to_string).collect()
        };
        let mut definitions = Vec::new();
        for term in words.stands_for.as_deref().map(|word| view.entities(word)).unwrap_or_default() {
            self.report.terms += 1;
            let description = views.all.get(term).and_then(|t| t.text(vocab::LABEL)).map(str::to_string);
            definitions.push(Definition { url: export::iri(&views.base, term), r#type: "businessDefinition", description });
        }
        Element {
            synonyms: texts(vocab::ALIAS).into_iter().filter(|alias| *alias != name).map(|synonym| Synonym { synonym }).collect(),
            description: view.text(vocab::DEFINITION).map(str::to_string),
            authoritative_definitions: definitions,
            name,
            ..Element::default()
        }
    }

    fn relationships(&mut self, view: &EntityView) -> Vec<Relationship> {
        let Some((word, property)) = self.words.references.as_deref().and_then(|word| Some((word, view.property(word)?))) else { return vec![] };
        let mut out: Vec<Relationship> = Vec::new();
        for value in &property.values {
            let ends = |table: &str, qualifier: &str| -> Option<Ends> {
                let names = self.names.get(table)?;
                let find = |c: &Value| c.as_str().and_then(|c| names.reference(c));
                let mut refs = value.qualifiers.get(qualifier)?.as_array()?.iter().map(find).collect::<Option<Vec<_>>>()?;
                Some(if refs.len() == 1 { Ends::One(refs.remove(0)) } else { Ends::Several(refs) })
            };
            let to = value.object.entity().filter(|to| self.wanted.contains(*to));
            let Some((from, to)) = to.and_then(|to| Some((ends(&view.id, "from_columns")?, ends(to, "to_columns")?))) else {
                *self.report.not_described.entry(word.to_string()).or_default() += 1;
                continue;
            };
            let cardinality = value.qualifiers.get(CARDINALITY).map(|v| Custom { property: CARDINALITY, value: v.clone() });
            out.push(Relationship { r#type: "foreignKey", from, to, custom_properties: cardinality.into_iter().collect() });
        }
        out
    }
}
