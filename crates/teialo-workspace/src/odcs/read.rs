//! `kind = "odcs"`: data contracts, from a file or a folder of them.
//!
//! A table that another source describes too, such as a dbt model, is the same
//! thing here: by the id the contract gives, or by its full name in the
//! database. What both say alike is said once; where they differ, both are kept
//! and the graph shows the conflict.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value, json};
use teialo_core::digest::hex_sha256;
use teialo_core::{Authority, Claim, Object, Page, Provenance, Record, Source, SourceError, SourceInfo, vocab};

use super::{CARDINALITY, ID, MEANINGS, VERSION, is_logically, name_parts, same_type};
use crate::behaviours::{Behaviours, Tables};
use crate::export::{self, NS};
use crate::kinds::{ConfiguredSource, SourceContext, SourceKind, settings};
use crate::workspace::{Result, WorkspaceError};

pub(crate) struct OdcsKind;

impl SourceKind for OdcsKind {
    fn name(&self) -> &str {
        "odcs"
    }

    fn configure(&self, table: &toml::Table) -> std::result::Result<Box<dyn ConfiguredSource>, String> {
        Ok(Box::new(settings::<Odcs>(table)?))
    }
}

/// A contract, or a folder with contracts anywhere inside it, relative to the
/// workspace root.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Odcs {
    path: String,
}

impl ConfiguredSource for Odcs {
    fn open(&self, cx: &SourceContext) -> Result<Box<dyn Source>> {
        let behaviours = Behaviours::load(cx.workspace, cx.store)?;
        let Some((table_type, words)) = behaviours.tables().cloned() else {
            return Err(WorkspaceError::Config(
                "no pack here says what a table is, so there is nowhere to keep what a data contract says: add the data-modelling or catalog-glossary pack as a source, or a newer version of the one you have"
                    .into(),
            ));
        };
        let known = Known::load(cx, &behaviours, &table_type, &words)?;
        Ok(Box::new(OdcsSource {
            info: cx.info.clone(),
            at: cx.resolve_path(&self.path),
            path: self.path.clone(),
            base: export::base(cx.workspace, &Default::default())?,
            table_type,
            words,
            known,
        }))
    }

    fn own_access(&self) -> bool {
        false
    }

    fn after_vocabulary(&self) -> bool {
        true
    }

    fn after_sources(&self) -> bool {
        true
    }
}

/// What the other sources say of tables and columns, and which terms there are.
#[derive(Default)]
struct Known {
    /// Table → the parts of its full name, and its columns.
    tables: BTreeMap<String, (Option<Vec<String>>, Vec<String>)>,
    /// What is said of each table and column, by predicate.
    said: BTreeMap<String, Vec<Claim>>,
    terms: BTreeSet<String>,
}

impl Known {
    fn load(cx: &SourceContext, behaviours: &Behaviours, table_type: &str, words: &Tables) -> Result<Self> {
        let now = cx.workspace.now();
        let about = |id: &str| -> Result<Vec<Claim>> {
            let records = cx.store.records_about(id)?.into_iter();
            let stated = |r: &Record| r.provenance.source_id != cx.info.id && r.provenance.authority != Authority::Proposed && r.claim.valid.holds_at(&now);
            Ok(records.filter(stated).map(|r| r.claim).collect())
        };
        let mut out = Self::default();
        for id in cx.store.subjects()? {
            let claims = about(&id)?;
            let types: Vec<&str> = claims.iter().filter(|c| c.predicate == vocab::TYPE).filter_map(|c| c.object.entity()).collect();
            if behaviours.glossary(&types).is_some() {
                out.terms.insert(id.clone());
            }
            if !types.contains(&table_type) {
                continue;
            }
            let relation = claims.iter().find(|c| words.relation.as_ref() == Some(&c.predicate)).and_then(|c| c.object.as_text()).map(name_parts);
            let columns: Vec<String> = claims.iter().filter(|c| c.predicate == words.columns).filter_map(|c| c.object.entity()).map(str::to_string).collect();
            for column in &columns {
                out.said.insert(column.clone(), about(column)?);
            }
            out.tables.insert(id.clone(), (relation, columns));
            out.said.insert(id, claims);
        }
        Ok(out)
    }

    fn of<'a>(&'a self, id: &str, predicate: &'a str) -> impl Iterator<Item = &'a Claim> {
        self.said.get(id).into_iter().flatten().filter(move |c| c.predicate == predicate)
    }

    /// The one table whose full name this is. Either name may leave out the
    /// database, never the schema.
    fn table(&self, name: &[String]) -> Option<&str> {
        let same = |known: &[String]| {
            let shared = known.len().min(name.len());
            shared >= 2 && known[known.len() - shared..] == name[name.len() - shared..]
        };
        let mut found = self.tables.iter().filter(|(_, (relation, _))| relation.as_deref().is_some_and(same));
        let (id, _) = found.next()?;
        found.next().is_none().then_some(id)
    }

    fn column(&self, table: &str, name: &str) -> Option<&str> {
        let (_, columns) = self.tables.get(table)?;
        let called = |id: &&String| {
            let last = id.strip_prefix(table).and_then(|rest| rest.strip_prefix('#'));
            last.is_some_and(|last| last.eq_ignore_ascii_case(name))
                || self.of(id, vocab::LABEL).any(|c| c.object.as_text().is_some_and(|label| label.eq_ignore_ascii_case(name)))
        };
        columns.iter().find(called).map(String::as_str)
    }
}

struct OdcsSource {
    info: SourceInfo,
    at: PathBuf,
    path: String,
    base: String,
    table_type: String,
    words: Tables,
    known: Known,
}

impl Source for OdcsSource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    fn fetch(&self, _cursor: Option<&str>) -> std::result::Result<Page, SourceError> {
        let source_id = || self.info.id.clone();
        let files = self.files().map_err(|e| SourceError::Unavailable { source_id: source_id(), message: format!("{}: {e}", self.path) })?;
        if files.is_empty() {
            let message = format!("there is no data contract in {}: their names end in `.odcs.yaml`", self.path);
            return Err(SourceError::Invalid { source_id: source_id(), message });
        }
        let mut read = Reading { source: self, left_out: BTreeMap::new(), notes: Notes::default(), records: Vec::new(), said: BTreeSet::new() };
        let mut version = String::new();
        let mut contracts = Vec::new();
        for (name, text) in &files {
            version += &format!("{name}\n{}\n", hex_sha256(text.as_bytes()));
            let contract = read.contract(name, text).map_err(|e| SourceError::Invalid { source_id: source_id(), message: format!("{name}: {e}") })?;
            contracts.extend(contract);
        }
        for at in 0..contracts.len() {
            read.say_contract(&contracts, at);
        }
        let notes = read.notes();
        Ok(Page { records: read.records, version: Some(format!("sha256:{}", hex_sha256(version.as_bytes()))), notes, ..Page::default() })
    }
}

impl OdcsSource {
    /// The contracts, by the name to tell each by.
    fn files(&self) -> std::io::Result<Vec<(String, String)>> {
        if !self.at.is_dir() {
            return Ok(vec![(self.path.clone(), std::fs::read_to_string(&self.at)?)]);
        }
        fn walk(folder: &Path, named: &str, out: &mut Vec<(String, String)>) -> std::io::Result<()> {
            for entry in std::fs::read_dir(folder)? {
                let entry = entry?;
                let Ok(name) = entry.file_name().into_string() else { continue };
                let (path, named) = (entry.path(), format!("{named}/{name}"));
                // A linked folder is not followed: it can lead back here.
                if entry.file_type()?.is_dir() && !name.starts_with('.') {
                    walk(&path, &named, out)?;
                } else if name.ends_with(".odcs.yaml") || name.ends_with(".odcs.yml") {
                    let text = std::fs::read_to_string(&path).map_err(|e| std::io::Error::new(e.kind(), format!("{named}: {e}")))?;
                    out.push((named, text));
                }
            }
            Ok(())
        }
        let mut out = Vec::new();
        walk(&self.at, self.path.trim_end_matches('/'), &mut out)?;
        out.sort();
        Ok(out)
    }
}

type Element = Map<String, Value>;

struct Contract {
    file: String,
    version: Option<String>,
    owner: Option<String>,
    tables: Vec<Table>,
}

struct Table {
    /// How the contract's own links name it: an id, or else its name.
    key: String,
    name: String,
    id: String,
    /// Full name in the database, if the contract gives one.
    relation: Option<String>,
    columns: Vec<Column>,
    element: Element,
}

struct Column {
    keys: Vec<String>,
    names: Vec<String>,
    /// As the database has it.
    name: String,
    id: String,
    element: Element,
}

#[derive(Default)]
struct Notes {
    /// Contracts that are not in force, with their status.
    not_in_force: Vec<String>,
    /// Contracts of a version newer than this program knows.
    newer: Vec<String>,
    variables: BTreeSet<String>,
    unknown_terms: BTreeSet<String>,
    unknown_targets: BTreeSet<String>,
    /// Tables with a full name that no other source's table has.
    unmatched: Vec<String>,
}

struct Reading<'a> {
    source: &'a OdcsSource,
    /// Fields no pack here has a word for.
    left_out: BTreeMap<String, usize>,
    notes: Notes,
    records: Vec<Record>,
    said: BTreeSet<String>,
}

fn elements(value: Option<&Value>) -> impl Iterator<Item = &Element> {
    value.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object)
}

/// Whether a field says nothing: `false`, a list with nothing in it.
fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::String(text) => text.trim().is_empty(),
        Value::Array(list) => list.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

fn custom<'a>(element: &'a Element, property: &str) -> Option<&'a Value> {
    elements(element.get("customProperties")).find(|p| p.get("property").and_then(Value::as_str) == Some(property))?.get("value")
}

/// Fields with a place here, or that only order or name things in the file.
const OF_A_CONTRACT: &[&str] = &["apiVersion", "kind", "id", "version", "name", "status", "schema", "team", "servers", "contractCreatedTs", "customProperties"];
const OF_BOTH: &[&str] = &[
    "id",
    "name",
    "physicalName",
    "physicalType",
    "logicalType",
    "businessName",
    "description",
    "synonyms",
    "authoritativeDefinitions",
    "customProperties",
    "relationships",
    "properties",
];
const OF_A_TABLE: &[&str] = &["dataGranularityDescription"];
const OF_A_COLUMN: &[&str] = &["primaryKey", "primaryKeyPosition", "unique", "items", "semanticType", "partitionKeyPosition"];

impl Reading<'_> {
    fn lose(&mut self, field: &str, count: usize) {
        if count > 0 {
            *self.left_out.entry(field.into()).or_default() += count;
        }
    }

    fn lose_others(&mut self, element: &Element, read: &[&[&str]]) {
        for (field, _) in element.iter().filter(|(field, value)| !is_empty(value) && !read.iter().any(|known| known.contains(&field.as_str()))) {
            self.lose(field, 1);
        }
    }

    /// The text of a field, with the defaults of its variables (`${NAME:-default}`)
    /// filled in. One without a default is for the tools that run the contract to
    /// know, so what needs it is left out.
    fn text(&mut self, element: &Element, field: &str) -> Option<String> {
        let text = match element.get(field)? {
            Value::String(text) => text.trim().to_string(),
            Value::Number(number) => number.to_string(),
            _ => return None,
        };
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some((before, (inside, after))) = rest.split_once("${").and_then(|(before, rest)| Some((before, rest.split_once('}')?))) {
            out += before;
            let (name, default) = inside.split_once(":-").map_or((inside, None), |(name, default)| (name, Some(default)));
            match default {
                Some(default) => out += default,
                None => {
                    self.notes.variables.insert(name.to_string());
                    return None;
                }
            }
            rest = after;
        }
        out += rest;
        (!out.is_empty()).then_some(out)
    }

    /// Read one contract's tables, or none if it is not in force.
    fn contract(&mut self, file: &str, text: &str) -> std::result::Result<Option<Contract>, String> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let root: Value = serde_norway::from_str(text).map_err(|e| format!("it is not the YAML it should be: {e}"))?;
        let root = root.as_object().ok_or("it is not a data contract: it has no fields")?;
        let given = |field: &str| root.get(field).and_then(Value::as_str).unwrap_or_default();
        if given("kind") != "DataContract" {
            return Err("it is not a data contract in ODCS: `kind` is not `DataContract`".into());
        }
        let version = given("apiVersion");
        let numbers: Vec<u32> = version.trim_start_matches('v').split('.').map_while(|n| n.parse().ok()).collect();
        match numbers[..] {
            [major, minor, _] if major == VERSION.0 => {
                if minor > VERSION.1 {
                    self.notes.newer.push(format!("{file} ({version})"));
                }
            }
            _ => {
                let asked = if version.is_empty() {
                    "it does not say which version of ODCS it is in (`apiVersion`)".into()
                } else {
                    format!("it is in ODCS `{version}`")
                };
                return Err(format!("{asked}, and only version 3 can be read"));
            }
        }
        let status = given("status").to_lowercase();
        if ["proposed", "draft", "retired"].contains(&status.as_str()) {
            self.notes.not_in_force.push(format!("{file} ({status})"));
            return Ok(None);
        }

        let servers: Vec<Vec<String>> = elements(root.get("servers")).map(|server| self.place(server)).collect::<BTreeSet<_>>().into_iter().collect();
        // Several places, such as test and live, are no one full name.
        let place = if let [place] = &servers[..] { place.clone() } else { vec![] };
        if servers.len() > 1 {
            self.lose("servers", servers.len());
        }
        let owner = self.owner(root.get("team"));
        self.lose_others(root, &[OF_A_CONTRACT]);
        let others = elements(root.get("customProperties")).count();
        self.lose("customProperties", others);

        let contract_id = self.text(root, "id").unwrap_or_else(|| file.to_string()).replace('#', "-");
        let mut tables = Vec::new();
        for element in elements(root.get("schema")) {
            let Some(name) = self.text(element, "name") else {
                self.lose("tables without a name", 1);
                continue;
            };
            let physical = self.text(element, "physicalName");
            let relation = {
                let own = physical.as_deref().unwrap_or(&name);
                let parts = name_parts(own).len();
                let missing = place.len().saturating_sub(parts - 1);
                let full = place[..missing].iter().map(String::as_str).chain([own]).collect::<Vec<_>>().join(".");
                (physical.is_some() || missing > 0 || parts > 1).then_some(full)
            };
            let stated = custom(element, ID).and_then(Value::as_str).filter(|id| !id.trim().is_empty() && !id.starts_with("onto:"));
            let known = match stated {
                Some(id) => Some(id.to_string()),
                None => relation.as_deref().and_then(|name| self.source.known.table(&name_parts(name))).map(str::to_string),
            };
            if known.is_none() && !self.source.known.tables.is_empty() {
                self.notes.unmatched.push(relation.clone().unwrap_or_else(|| name.clone()));
            }
            let id = known.unwrap_or_else(|| format!("table:{contract_id}.{}", name.replace('#', "-")));
            let mut columns = Vec::new();
            self.columns(&id, element, &[], &[], &[], &mut columns);
            tables.push(Table { key: self.text(element, "id").unwrap_or_else(|| name.clone()), name, id, relation, columns, element: element.clone() });
        }
        Ok(Some(Contract { file: file.into(), version: self.text(root, "version"), owner, tables }))
    }

    /// Where a server keeps its tables: the database and schema, as far as it
    /// has them, by the names each kind of server has for those.
    fn place(&mut self, server: &Element) -> Vec<String> {
        let mut first = |fields: &[&str]| fields.iter().find_map(|field| self.text(server, field));
        let (database, schema) = (first(&["catalog", "project", "database"]), first(&["schema", "dataset"]));
        // A schema alone is a place. A database alone is one where it has no schemas.
        [database, schema].into_iter().flatten().collect()
    }

    /// The team that answers for the data: `team` is one with a name, or, before
    /// version 3.1, a list of people.
    fn owner(&mut self, team: Option<&Value>) -> Option<String> {
        if let Some(team) = team.and_then(Value::as_object) {
            let members = elements(team.get("members")).count();
            self.lose("team members", members);
            return self.text(team, "name");
        }
        let people: Vec<&Element> = elements(team).collect();
        let owns = |p: &&&Element| p.get("role").and_then(Value::as_str).is_some_and(|role| role.eq_ignore_ascii_case("owner")) && !p.contains_key("dateOut");
        let owners: Vec<&&Element> = people.iter().filter(owns).collect();
        let owner = if let [owner] = owners[..] { self.text(owner, "name").or_else(|| self.text(owner, "username")) } else { None };
        self.lose("team members", people.len() - usize::from(owner.is_some()));
        owner
    }

    /// A table's columns, and the fields inside a column that has some.
    fn columns(&mut self, table: &str, element: &Element, keys: &[String], names: &[String], physical: &[String], out: &mut Vec<Column>) {
        for column in elements(element.get("properties")) {
            let Some(name) = self.text(column, "name") else {
                self.lose("columns without a name", 1);
                continue;
            };
            // Computed when someone asks, so there is no such column to find.
            if column.get("semanticType").and_then(Value::as_str) == Some("measure") {
                self.lose("measures", 1);
                continue;
            }
            let and = |parts: &[String], last: String| [parts, &[last]].concat();
            let keys = and(keys, self.text(column, "id").unwrap_or_else(|| name.clone()));
            let physical = and(physical, self.text(column, "physicalName").unwrap_or_else(|| name.clone()));
            let names = and(names, name);
            let path = physical.join(".");
            let stated = custom(column, ID).and_then(Value::as_str).filter(|id| !id.trim().is_empty() && !id.starts_with("onto:"));
            let known = || self.source.known.column(table, &path).or_else(|| self.source.known.column(table, &names.join(".")));
            let id = stated.or_else(known).map_or_else(|| format!("{table}#{path}"), str::to_string);
            out.push(Column { keys: keys.clone(), names: names.clone(), name: path, id, element: column.clone() });
            self.columns(table, column, &keys, &names, &physical, out);
            if let Some(items) = column.get("items").and_then(Value::as_object) {
                self.columns(table, items, &keys, &names, &physical, out);
            }
        }
    }

    fn say_contract(&mut self, contracts: &[Contract], at: usize) {
        let contract = &contracts[at];
        let words = self.source.words.clone();
        for table in &contract.tables {
            let element = &table.element;
            let locator = format!("{}#{}", contract.file, table.name);
            let from = From { locator: &locator, version: contract.version.as_deref() };
            let id = table.id.as_str();
            self.say(&from, Claim::relation(id, vocab::TYPE, self.source.table_type.as_str()));
            self.name(&from, id, &table.name, element);
            self.literal(&from, id, words.kind.as_deref(), element, "physicalType");
            self.literal(&from, id, words.grain.as_deref(), element, "dataGranularityDescription");
            if let (Some(word), Some(owner)) = (&words.owner, &contract.owner) {
                self.say(&from, Claim::literal(id, word, owner.as_str()));
            }
            // A table found by its full name has it already, as its own source writes it.
            if let (Some(word), Some(relation), false) =
                (&words.relation, &table.relation, self.source.known.of(id, words.relation.as_deref().unwrap_or_default()).next().is_some())
            {
                self.say(&from, Claim::literal(id, word, relation.as_str()));
            }
            self.meanings(&from, id, element);
            self.lose_others(element, &[OF_BOTH, OF_A_TABLE]);
            for relationship in elements(element.get("relationships")) {
                self.relationship(&from, contracts, at, table, relationship, Start::Given);
            }

            let mut key: Vec<(i64, &str)> = Vec::new();
            for column in &table.columns {
                let (element, id) = (&column.element, column.id.as_str());
                let locator = format!("{locator}.{}", column.names.join("."));
                let from = From { locator: &locator, version: contract.version.as_deref() };
                self.say(&from, Claim::relation(&table.id, &words.columns, id));
                self.say(&from, Claim::relation(id, vocab::TYPE, &words.column_type));
                self.name(&from, id, &column.name, element);
                if column.names.join(".") != column.name {
                    self.alias(&from, id, &column.names.join("."));
                }
                if let Some(word) = &words.data_type {
                    let physical = self.text(element, "physicalType");
                    if let Some(given) = physical.clone().or_else(|| self.text(element, "logicalType")) {
                        let agrees = |known: &str| if physical.is_some() { same_type(&given, known) } else { is_logically(&given, known) };
                        self.say_unless(&from, Claim::literal(id, word, given.as_str()), |c| c.object.as_text().is_some_and(agrees));
                    }
                }
                let is = |field: &str| element.get(field) == Some(&Value::Bool(true));
                if is("primaryKey") {
                    let position = element.get("primaryKeyPosition").and_then(Value::as_i64).unwrap_or(i64::MAX);
                    key.push((position, &column.name));
                }
                if let (Some(word), true) = (&words.unique_key, is("unique")) {
                    self.key(&from, &table.id, word, vec![&column.name]);
                }
                self.meanings(&from, id, element);
                self.lose_others(element, &[OF_BOTH, OF_A_COLUMN]);
                for relationship in elements(element.get("relationships")) {
                    self.relationship(&from, contracts, at, table, relationship, Start::Of(column));
                }
            }
            // As listed, where the contract gives no positions.
            key.sort_by_key(|(position, _)| *position);
            if let (Some(word), false) = (&words.primary_key, key.is_empty()) {
                self.key(&from, &table.id, word, key.into_iter().map(|(_, name)| name).collect());
            }
        }
    }

    /// State `claim`, unless it was already, or another source says the same in
    /// other words. Both would then show as two answers to one question.
    fn say_unless(&mut self, from: &From, claim: Claim, same: impl Fn(&Claim) -> bool) {
        let id = claim.id();
        let known: Vec<String> =
            self.source.known.of(&claim.subject, &claim.predicate).filter(|c| c.object == claim.object || same(c)).map(Claim::id).collect();
        let said_otherwise = !known.is_empty() && !known.contains(&id);
        if said_otherwise || !self.said.insert(id) {
            return;
        }
        let provenance = Provenance {
            locator: Some(from.locator.to_string()),
            source_version: from.version.map(str::to_string),
            ..Provenance::new(&self.source.info.id, self.source.info.layer, Authority::Declared)
        };
        self.records.push(Record { claim, provenance });
    }

    fn say(&mut self, from: &From, claim: Claim) {
        // A capital or a space more is no other answer.
        let plain = |c: &Claim| c.object.as_text().map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase());
        let given = plain(&claim);
        self.say_unless(from, claim, |known| given.is_some() && plain(known) == given);
    }

    fn literal(&mut self, from: &From, id: &str, word: Option<&str>, element: &Element, field: &str) {
        match (word, self.text(element, field)) {
            (Some(word), Some(text)) => self.say(from, Claim::literal(id, word, text)),
            (None, Some(_)) => self.lose(field, 1),
            (_, None) => {}
        }
    }

    fn alias(&mut self, from: &From, id: &str, name: &str) {
        self.say(from, Claim::literal(id, vocab::ALIAS, name));
    }

    /// The names of a table or column, and what it is.
    fn name(&mut self, from: &From, id: &str, name: &str, element: &Element) {
        // Its own source names it. What a contract calls it helps to find it.
        let named: Vec<&str> = self.source.known.of(id, vocab::LABEL).filter_map(|c| c.object.as_text()).collect();
        if named.is_empty() || named.contains(&name) {
            self.say(from, Claim::literal(id, vocab::LABEL, name));
        } else if !named.iter().any(|known| known.eq_ignore_ascii_case(name)) {
            self.alias(from, id, name);
        }
        let mut others: Vec<String> = self.text(element, "businessName").into_iter().collect();
        for synonym in elements(element.get("synonyms")) {
            others.extend(self.text(synonym, "synonym"));
        }
        for other in others.iter().filter(|other| *other != name) {
            self.alias(from, id, other);
        }
        if let Some(text) = self.text(element, "description") {
            self.say(from, Claim::literal(id, vocab::DEFINITION, text));
        }
        let others = elements(element.get("customProperties")).filter(|p| p.get("property").and_then(Value::as_str) != Some(ID)).count();
        self.lose("customProperties", others);
    }

    /// Links to what it means: only those to a term that a source here describes.
    fn meanings(&mut self, from: &From, id: &str, element: &Element) {
        for link in elements(element.get("authoritativeDefinitions")) {
            let kind: String = link.get("type").and_then(Value::as_str).unwrap_or_default().split_whitespace().collect::<String>().to_lowercase();
            let (Some(word), true) = (self.source.words.stands_for.clone(), MEANINGS.contains(&kind.as_str())) else {
                self.lose("authoritativeDefinitions", 1);
                continue;
            };
            let Some(url) = self.text(link, "url") else { continue };
            let term = match export::id_under(&self.source.base, &url) {
                Some(own) => Some(own),
                None => (export::is_address(&url) && !url.starts_with(NS)).then(|| url.clone()),
            };
            match term.filter(|term| self.source.known.terms.contains(term)) {
                Some(term) => self.say(from, Claim::relation(id, &word, &term)),
                None => _ = self.notes.unknown_terms.insert(url),
            }
        }
    }

    fn key(&mut self, from: &From, table: &str, word: &str, columns: Vec<&str>) {
        let mut claim = Claim::literal(table, word, json!(columns));
        claim.qualifiers.insert("basis".into(), "declared".into());
        let set = |columns: &[&str]| columns.iter().map(|c| c.to_lowercase()).collect::<BTreeSet<_>>();
        self.say_unless(from, claim, |known| match &known.object {
            Object::Literal(Value::Array(names)) => set(&names.iter().filter_map(Value::as_str).collect::<Vec<_>>()) == set(&columns),
            known => known.as_text().is_some_and(|name| set(&[name]) == set(&columns)),
        });
    }

    fn relationship(&mut self, from: &From, contracts: &[Contract], at: usize, table: &Table, relationship: &Element, start: Start) {
        let kind = relationship.get("type").and_then(Value::as_str).unwrap_or("foreignKey");
        let (Some(word), "foreignKey") = (self.source.words.references.clone(), kind) else { return self.lose("relationships", 1) };
        let to = texts(relationship.get("to"));
        let find = |refs: &[String]| refs.iter().map(|r| target(contracts, at, r)).collect::<Option<Vec<_>>>();
        let (ends, starts) = match start {
            Start::Of(column) => (vec![], Some(vec![(table, column)])),
            Start::Given => {
                let ends = texts(relationship.get("from"));
                let starts = find(&ends);
                (ends, starts)
            }
        };
        let (Some(starts), Some(targets)) = (starts, find(&to)) else {
            self.notes.unknown_targets.extend(ends.iter().chain(&to).filter(|r| target(contracts, at, r).is_none()).cloned());
            return;
        };
        let one = |ends: &[(&Table, &Column)]| ends.first().map(|(t, _)| t.id.clone()).filter(|id| ends.iter().all(|(t, _)| t.id == *id));
        let (Some(start), Some(other)) = (one(&starts), one(&targets)) else { return self.lose("relationships", 1) };
        if start != table.id || starts.len() != targets.len() {
            return self.lose("relationships", 1);
        }
        let names = |ends: &[(&Table, &Column)]| json!(ends.iter().map(|(_, c)| c.name.as_str()).collect::<Vec<_>>());
        let mut claim = Claim::relation(&start, &word, &other);
        claim.qualifiers.insert("from_columns".into(), names(&starts));
        claim.qualifiers.insert("to_columns".into(), names(&targets));
        claim.qualifiers.insert("basis".into(), "declared".into());
        if let Some(given) = custom(relationship, CARDINALITY).filter(|v| v.is_string()) {
            claim.qualifiers.insert(CARDINALITY.into(), given.clone());
        }
        let columns = claim.qualifiers.clone();
        self.say_unless(from, claim, |known| {
            known.object.entity() == Some(&other)
                && ["from_columns", "to_columns"]
                    .iter()
                    .all(|q| known.qualifiers.get(*q).map(|v| v.to_string().to_lowercase()) == columns.get(*q).map(|v| v.to_string().to_lowercase()))
        });
    }

    fn notes(&mut self) -> Vec<String> {
        let Notes { not_in_force, newer, variables, unknown_terms, unknown_targets, unmatched } = std::mem::take(&mut self.notes);
        let some = |list: Vec<String>| {
            let more = list.len().saturating_sub(5);
            let shown = list.into_iter().take(5).collect::<Vec<_>>().join(", ");
            if more > 0 { format!("{shown} and {more} more") } else { shown }
        };
        let mut out = Vec::new();
        if !not_in_force.is_empty() {
            out.push(format!("left out contracts that are not in force: {}.", some(not_in_force)));
        }
        if !newer.is_empty() {
            out.push(format!("in a newer version of ODCS than 3.{}, so what that version added is left out: {}.", VERSION.1, some(newer)));
        }
        if !unmatched.is_empty() {
            out.push(format!(
                "kept as tables of their own, as no other source has a table with their full name: {}. To tie one to a table you have, give it the custom property `{ID}` in the contract.",
                some(unmatched)
            ));
        }
        if !unknown_terms.is_empty() {
            out.push(format!("left out links to definitions that no source here has: {}.", some(unknown_terms.into_iter().collect())));
        }
        if !unknown_targets.is_empty() {
            out.push(format!("left out relationships with columns that the contracts do not have: {}.", some(unknown_targets.into_iter().collect())));
        }
        if !variables.is_empty() {
            out.push(format!("left out what needs a variable that has no default: {}.", some(variables.into_iter().collect())));
        }
        if !self.left_out.is_empty() {
            let fields: Vec<String> = self.left_out.iter().map(|(field, n)| format!("{field} {n}")).collect();
            out.push(format!("left out what your packs have no word for: {}.", fields.join(", ")));
        }
        out
    }
}

/// Where a relationship starts: at the column it is written on, or where it says.
enum Start<'a> {
    Of(&'a Column),
    Given,
}

/// Where in a contract something is said.
struct From<'a> {
    locator: &'a str,
    version: Option<&'a str>,
}

fn texts(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::String(one)) => vec![one.clone()],
        Some(Value::Array(several)) => several.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        _ => vec![],
    }
}

/// The column a reference names: `table.column` by name, or
/// `schema/<id>/properties/<id>`, after `<file>#` if it is in another contract.
fn target<'a>(contracts: &'a [Contract], at: usize, reference: &str) -> Option<(&'a Table, &'a Column)> {
    let (contract, path) = match reference.split_once('#') {
        Some((file, path)) if !file.is_empty() => {
            let folder = contracts[at].file.rsplit_once('/').map_or("", |(folder, _)| folder);
            let mut parts: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
            for part in file.split('/') {
                match part {
                    "." => {}
                    ".." => _ = parts.pop()?,
                    part => parts.push(part),
                }
            }
            let file = parts.join("/");
            (contracts.iter().find(|c| c.file.trim_start_matches("./") == file)?, path)
        }
        Some((_, path)) => (&contracts[at], path),
        None => (&contracts[at], reference),
    };
    let path = path.trim_start_matches('/');
    if let Some(rest) = path.strip_prefix("schema/") {
        let mut parts = rest.split("/properties/");
        let table = contract.tables.iter().find(|t| Some(t.key.as_str()) == rest.split("/properties/").next())?;
        parts.next();
        let keys: Vec<&str> = parts.collect();
        return Some((table, table.columns.iter().find(|c| c.keys == keys)?));
    }
    // A table's name can have a dot in it.
    contract.tables.iter().find_map(|table| {
        let column = path.strip_prefix(&table.name)?.strip_prefix('.')?;
        Some((table, table.columns.iter().find(|c| c.names.join(".") == column)?))
    })
}
