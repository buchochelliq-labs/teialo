//! The graph in an open format, for tools that know nothing of Teialo.
//!
//! [`Graph::export_jsonld`](crate::graph::Graph::export_jsonld) writes JSON-LD 1.1
//! with one named graph per source, so who said what survives. Each graph says its facts twice, for two kinds of reader:
//!
//! - **Plainly**, for tools that read standard vocabularies: what holds now,
//!   in SKOS, RDFS or whatever term the predicate maps to
//!   ([`vocab::MAPS_TO`]), or else in the team's own.
//! - **As statements** (`rdf:Statement`), with nothing left out: every fact
//!   as its source gave it, whenever it holds, with its authority, dates,
//!   qualifiers, locator and reviewer.
//!
//! `docs/VOCABULARY.md` specifies the terms and how an id becomes an IRI.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use serde::Serialize;
use serde_json::{Map, Value, json};
use teialo_core::canonical::Instant;
use teialo_core::{Authority, Claim, Object, Provenance, Record, Validity, vocab};
use teialo_store::{SourceState, Store};

use crate::rdf::{is_iri, nested};
use crate::workspace::{Result, Workspace, WorkspaceError};

/// Teialo's own terms: `onto:authority` is `<NS>authority`, which is where the
/// term is described. It is part of the names in every exported file, so it is the
/// same for everyone and never changes. Nothing here fetches it.
pub const NS: &str = "https://teialo.buchochelliq-labs.com/ns#";

/// What ids become IRIs under when the workspace does not say. It names
/// nothing outside this workspace: set `[export] base` to share an export.
pub const DEFAULT_BASE: &str = "urn:x-teialo:";

/// The vocabularies [`vocab::MAPS_TO`] can name by prefix.
pub const STANDARDS: &[(&str, &str)] = &[
    ("dcat", "http://www.w3.org/ns/dcat#"),
    ("dcterms", "http://purl.org/dc/terms/"),
    ("foaf", "http://xmlns.com/foaf/0.1/"),
    ("org", "http://www.w3.org/ns/org#"),
    ("prov", "http://www.w3.org/ns/prov#"),
    ("rdfs", "http://www.w3.org/2000/01/rdf-schema#"),
    ("schema", "https://schema.org/"),
    ("skos", "http://www.w3.org/2004/02/skos/core#"),
    ("vcard", "http://www.w3.org/2006/vcard/ns#"),
];

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XSD: &str = "http://www.w3.org/2001/XMLSchema#";

/// What to export.
#[derive(Clone, Debug, Default)]
pub struct ExportRequest {
    /// Only these sources; all of them by default.
    pub sources: Option<Vec<String>>,
    /// What ids become IRIs under, in place of the workspace's `[export] base`.
    pub base: Option<String>,
}

/// What an export holds, and what it leaves out.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ExportReport {
    /// Facts written, by source id.
    pub sources: BTreeMap<String, usize>,
    /// Facts left out because `onto:scope` limits who may read them.
    pub withheld: usize,
}

/// Whether `text` can be a standard's term: `skos:broader`, with a prefix in
/// [`STANDARDS`], or a whole `https://` address.
pub fn check_term(text: &str) -> std::result::Result<(), String> {
    let known = text.split_once(':').is_some_and(|(prefix, name)| {
        STANDARDS.iter().any(|(p, _)| *p == prefix) && !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    });
    if known || is_web_address(text) {
        return Ok(());
    }
    let prefixes: Vec<&str> = STANDARDS.iter().map(|(p, _)| *p).collect();
    Err(format!("`maps_to` is `{text}`, which is neither a term such as `skos:broader` (prefixes: {}) nor an https:// address", prefixes.join(", ")))
}

/// Whether ids can go straight after `text` to make an absolute IRI.
pub fn check_base(text: &str) -> std::result::Result<(), String> {
    let urn = text.strip_prefix("urn:").is_some_and(|rest| rest.len() > 1 && rest.chars().all(|c| c.is_ascii_alphanumeric() || "-._:".contains(c)));
    if (urn || is_web_address(text)) && text.ends_with(['/', '#', ':']) {
        return Ok(());
    }
    Err(format!("the export's base is `{text}`; it must be an address such as `https://data.example.com/ontology/`, ending in `/` or `#`"))
}

/// Whether an id names the same thing everywhere, and so is its own IRI.
pub(crate) fn is_address(id: &str) -> bool {
    is_web_address(id)
        || id
            .strip_prefix("urn:")
            .and_then(|rest| rest.split_once(':'))
            .is_some_and(|(space, name)| space.len() > 1 && space.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !name.is_empty() && is_path(name))
}

/// The IRI of an entity, type or predicate.
pub(crate) fn iri(base: &str, id: &str) -> String {
    match id.strip_prefix("onto:") {
        Some(term) => format!("{NS}{}", encode(term)),
        None if is_address(id) && !id.starts_with(base) && !id.starts_with(NS) => id.to_string(),
        None => format!("{base}{}", encode(id)),
    }
}

/// The id that [`iri`] made `iri` from, if it is under `base`.
pub(crate) fn id_under(base: &str, iri: &str) -> Option<String> {
    let encoded = iri.strip_prefix(base).filter(|rest| !rest.is_empty())?;
    let mut bytes = Vec::new();
    let mut rest = encoded.as_bytes();
    while let [first, tail @ ..] = rest {
        let hex = (*first == b'%').then(|| std::str::from_utf8(tail.get(..2)?).ok()).flatten();
        bytes.push(hex.map_or(Some(*first), |hex| u8::from_str_radix(hex, 16).ok())?);
        rest = &tail[if hex.is_some() { 2 } else { 0 }..];
    }
    String::from_utf8(bytes).ok().filter(|id| encode(id) == encoded)
}

/// The whole address of a term that [`check_term`] accepts.
pub(crate) fn expand(term: &str) -> String {
    let standard = term.split_once(':').and_then(|(prefix, name)| Some(format!("{}{name}", STANDARDS.iter().find(|(p, _)| *p == prefix)?.1)));
    standard.unwrap_or_else(|| term.to_string())
}

/// Characters an IRI can have after its host, with whole `%` escapes.
pub(crate) fn is_path(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    rest.matches('#').count() <= 1
        && rest.chars().all(|c| c.is_alphanumeric() || "-._~:/?#@!$&'()*+,;=%".contains(c))
        && bytes.iter().enumerate().all(|(i, b)| *b != b'%' || bytes.get(i + 1..i + 3).is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit)))
}

/// An `http(s)` address that is an IRI as it stands.
pub(crate) fn is_web_address(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")) else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (name, port) = host.split_once(':').unwrap_or((host, ""));
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') && port.chars().all(|c| c.is_ascii_digit()) && is_path(rest)
}

/// Two ids never get the same text, and it can be read back.
pub(crate) fn encode(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~:".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// What the packs map to standard terms, as resolved now.
#[derive(Default)]
pub(crate) struct Mappings {
    /// Id of a type or predicate → the term.
    pub terms: BTreeMap<String, String>,
    /// Predicates whose value is a literal.
    pub literal: BTreeSet<String>,
    pub types: BTreeSet<String>,
    /// Predicate → the type of what it leads to.
    #[cfg(feature = "rdf")]
    pub ranges: BTreeMap<String, String>,
}

impl Mappings {
    pub fn load(workspace: &Workspace, store: &dyn Store) -> Result<Self> {
        let mut out = Self::default();
        let ids: BTreeSet<String> = store.records_with_predicate(vocab::MAPS_TO)?.into_iter().map(|r| r.claim.subject).collect();
        let (schema, resolver) = (workspace.schema(store)?, workspace.resolver(Some(workspace.now())));
        for id in ids {
            let view = resolver.resolve_entity(&id, &store.records_about(&id)?, &schema);
            let text = |predicate: &str| view.property(predicate).and_then(|p| p.values.first()).and_then(|v| v.object.as_text());
            // A source that is not a pack can state anything.
            let Some(term) = text(vocab::MAPS_TO).filter(|term| check_term(term).is_ok()) else { continue };
            match text(vocab::RANGE) {
                Some("literal") => _ = out.literal.insert(id.clone()),
                #[cfg(feature = "rdf")]
                Some(range) => _ = out.ranges.insert(id.clone(), range.to_string()),
                _ => {}
            }
            if view.entities(vocab::TYPE).contains(&vocab::TYPE_TYPE) {
                out.types.insert(id.clone());
            }
            out.terms.insert(id, term.to_string());
        }
        Ok(out)
    }
}

struct Writer {
    base: String,
    now: String,
    mappings: Mappings,
}

impl Writer {
    fn context(&self) -> Value {
        let under = |path: &str| json!({ "@id": format!("{}{path}", self.base), "@prefix": true });
        let mut context = Map::from_iter(STANDARDS.iter().map(|(prefix, iri)| (prefix.to_string(), json!(iri))));
        context.extend([
            ("@version".into(), json!(1.1)),
            ("rdf".into(), json!(RDF)),
            ("xsd".into(), json!(XSD)),
            ("teialo".into(), json!(NS)),
            // Ids have their `/` encoded, so none is under these three.
            ("id".into(), under("")),
            ("source".into(), under("source/")),
            ("claim".into(), under("claim/")),
            ("agent".into(), under("agent/")),
        ]);
        Value::Object(context)
    }

    /// The IRI of an entity, type or predicate, with the context's prefixes.
    fn iri(&self, id: &str) -> String {
        match id.strip_prefix("onto:") {
            Some(term) => format!("teialo:{}", encode(term)),
            None if is_address(id) && !id.starts_with(&self.base) && !id.starts_with(NS) => id.to_string(),
            None => format!("id:{}", encode(id)),
        }
    }

    fn object(&self, object: &Object) -> Value {
        match object {
            Object::Entity(id) => json!({ "@id": self.iri(id) }),
            Object::Literal(value) => literal(value),
        }
    }

    fn source(&self, state: &SourceState) -> Map<String, Value> {
        let SourceState { source_id, kind, layer, version, synced_at, record_count: _ } = state;
        let mut node = Map::from_iter([
            ("@id".to_string(), json!(format!("source:{}", encode(source_id)))),
            ("@type".to_string(), json!(["teialo:Source", "prov:Entity"])),
            ("teialo:kind".to_string(), json!(kind)),
            ("teialo:layer".to_string(), json!(layer)),
            ("prov:generatedAtTime".to_string(), moment(synced_at)),
        ]);
        node.extend(version.as_ref().map(|version| ("teialo:version".to_string(), json!(version))));
        node
    }

    /// The fact as its source gave it.
    fn statement(&self, record: &Record) -> Map<String, Value> {
        // Each named, so that a new one cannot be forgotten: see `crate::takeout`.
        let Record { claim, provenance } = record;
        let Claim { subject, predicate, object, qualifiers, valid: Validity { from, until } } = claim;
        let Provenance { source_id: _, layer: _, authority, locator, source_version, retrieved_at, rationale, attributed_to, derived_from } = provenance;
        let mut node = Map::from_iter([
            ("@id".to_string(), json!(format!("claim:{}", encode(&claim.id())))),
            ("@type".to_string(), json!("rdf:Statement")),
            ("rdf:subject".to_string(), json!({ "@id": self.iri(subject) })),
            ("rdf:predicate".to_string(), json!({ "@id": self.iri(predicate) })),
            ("rdf:object".to_string(), self.object(object)),
            ("teialo:authority".to_string(), json!(authority)),
        ]);
        let mut add = |name: &str, value: Option<Value>| node.extend(value.map(|value| (name.to_string(), value)));
        add("teialo:qualifiers", (!qualifiers.is_empty()).then(|| json_literal(&json!(qualifiers))));
        add("teialo:valid_from", from.as_deref().map(moment));
        add("teialo:valid_until", until.as_deref().map(moment));
        add("teialo:locator", locator.as_ref().map(|v| json!(v)));
        add("teialo:source_version", source_version.as_ref().map(|v| json!(v)));
        add("teialo:retrieved_at", retrieved_at.as_deref().map(moment));
        add("teialo:rationale", rationale.as_ref().map(|v| json!(v)));
        add(
            "prov:wasAttributedTo",
            attributed_to.as_ref().map(|name| json!({ "@id": format!("agent:{}", encode(name)), "@type": "prov:Agent", "rdfs:label": name })),
        );
        let derived: Vec<Value> = derived_from.iter().map(|id| json!({ "@id": format!("claim:{}", encode(id)) })).collect();
        add("prov:wasDerivedFrom", (!derived.is_empty()).then(|| json!(derived)));
        node
    }

    /// The fact as one property of its subject, in a standard's term if there
    /// is one: every property and value to add to the subject's node.
    fn plain(&self, claim: &Claim) -> Vec<(String, Value)> {
        let Claim { predicate, object, .. } = claim;
        let text = object.as_text();
        let standard = match (predicate.as_str(), object) {
            (vocab::TYPE, Object::Entity(id)) => {
                let term = match id.as_str() {
                    vocab::TYPE_TYPE => Some("rdfs:Class"),
                    vocab::PREDICATE_TYPE => Some("rdf:Property"),
                    _ => self.mappings.terms.get(id).map(String::as_str),
                };
                let own = json!(self.iri(id));
                return std::iter::once(own).chain(term.map(|t| json!(t))).map(|t| ("@type".to_string(), t)).collect();
            }
            // Not for a word that says in one text what the standard says of a
            // thing in between: it is no kind of the standard's property.
            (vocab::MAPS_TO, _) if self.mappings.literal.contains(&claim.subject) && text.is_some_and(|term| nested(&expand(term)).is_some()) => return vec![],
            (vocab::MAPS_TO, _) if text.is_some_and(|term| check_term(term).is_ok()) => {
                let is_type = self.mappings.types.contains(&claim.subject);
                return vec![(if is_type { "rdfs:subClassOf" } else { "rdfs:subPropertyOf" }.to_string(), json!({ "@id": text }))];
            }
            (vocab::LABEL, _) if text.is_some() => Some("skos:prefLabel"),
            (vocab::ALIAS, _) if text.is_some() => Some("skos:altLabel"),
            (vocab::HIDDEN_ALIAS, _) if text.is_some() => Some("skos:hiddenLabel"),
            (vocab::DEFINITION, _) if text.is_some() => Some("skos:definition"),
            (vocab::SUBTYPE_OF, Object::Entity(_)) => Some("rdfs:subClassOf"),
            _ if text.is_some()
                && let Some(term) = self.mappings.terms.get(predicate)
                && let Some(nested) = nested(&expand(term)) =>
            {
                let text = text.expect("checked above");
                if nested.address && !is_iri(text) {
                    return vec![(self.iri(predicate), self.object(object))];
                }
                let value = if nested.address { json!({ "@id": text }) } else { json!(text) };
                return vec![(nested.property.to_string(), json!({ "@type": nested.class, nested.values[0]: value }))];
            }
            // A term for a link says nothing true of a text, nor the other way.
            _ => self.mappings.terms.get(predicate).filter(|_| self.mappings.literal.contains(predicate) == object.entity().is_none()).map(String::as_str),
        };
        vec![(standard.map_or_else(|| self.iri(predicate), str::to_string), self.object(object))]
    }

    fn holds(&self, record: &Record) -> bool {
        record.provenance.authority != Authority::Proposed && record.claim.valid.holds_at(&self.now)
    }

    fn graph(&self, records: &[Record]) -> Vec<Map<String, Value>> {
        let mut entities: BTreeMap<&str, Map<String, Value>> = BTreeMap::new();
        for record in records.iter().filter(|r| self.holds(r)) {
            let node = entities.entry(&record.claim.subject).or_insert_with(|| Map::from_iter([("@id".to_string(), json!(self.iri(&record.claim.subject)))]));
            for (property, value) in self.plain(&record.claim) {
                let values = node.entry(property).or_insert_with(|| json!([])).as_array_mut().expect("only lists are put here");
                if !values.contains(&value) {
                    values.push(value);
                }
            }
        }
        entities.into_values().chain(records.iter().map(|r| self.statement(r))).collect()
    }
}

/// A literal that reads back as the same value: JSON-LD would turn `1.0` into
/// `1`, and lose digits of a large number, if it were given as a number.
fn literal(value: &Value) -> Value {
    let typed = |datatype: &str| json!({ "@value": value.to_string(), "@type": datatype });
    match value {
        Value::String(text) => json!(text),
        Value::Bool(_) => typed("xsd:boolean"),
        Value::Number(n) if n.is_i64() || n.is_u64() => typed("xsd:integer"),
        Value::Number(_) => typed("xsd:double"),
        Value::Null | Value::Array(_) | Value::Object(_) => json_literal(value),
    }
}

fn json_literal(value: &Value) -> Value {
    json!({ "@value": value.to_string(), "@type": "rdf:JSON" })
}

/// A date as its source wrote it, typed if it is written as XML Schema does.
fn moment(text: &str) -> Value {
    let datatype = date_type(text).filter(|datatype| ["xsd:date", "xsd:dateTime"].contains(datatype));
    datatype.map_or_else(|| json!(text), |datatype| json!({ "@value": text, "@type": datatype }))
}

/// The XML Schema type of a date that is written as one.
pub(crate) fn date_type(text: &str) -> Option<&'static str> {
    let digits = |part: &str, n: usize| part.len() == n && part.chars().all(|c| c.is_ascii_digit());
    match text.split_once('-') {
        None if digits(text, 4) => return Some("xsd:gYear"),
        Some((year, month)) if digits(year, 4) && digits(month, 2) => return Some("xsd:gYearMonth"),
        _ => {}
    }
    match text.split_once('T') {
        _ if Instant::parse(text).is_none() => None,
        None => (text.len() == 10).then_some("xsd:date"),
        Some((date, clock)) => {
            let (time, zone) = clock.split_at(clock.find(['Z', '+', '-']).unwrap_or(clock.len()));
            let offset = zone.len() == 6 && zone.as_bytes()[3] == b':' && zone[1..3] < *"14";
            let whole = date.len() == 10 && time.matches(':').count() == 2;
            (whole && (zone.is_empty() || zone == "Z" || offset)).then_some("xsd:dateTime")
        }
    }
}

/// The base an export's names are under.
pub(crate) fn base(workspace: &Workspace, request: &ExportRequest) -> Result<String> {
    let base = request.base.as_deref().or(workspace.config.export.base.as_deref()).unwrap_or(DEFAULT_BASE);
    check_base(base).map_err(WorkspaceError::Config)?;
    Ok(base.to_string())
}

/// The sources to export.
pub(crate) fn sources(store: &dyn Store, request: &ExportRequest) -> Result<Vec<SourceState>> {
    let mut states = store.sources()?;
    if let Some(only) = &request.sources {
        if let Some(unknown) = only.iter().find(|id| !states.iter().any(|s| s.source_id == **id)) {
            return Err(WorkspaceError::Config(format!("no synced source `{unknown}` to export")));
        }
        states.retain(|s| only.contains(&s.source_id));
    }
    Ok(states)
}

/// Write `store` as JSON-LD: the same text for the same records, with one
/// entity or statement a line, so two exports can be compared.
pub(crate) fn jsonld(workspace: &Workspace, store: &dyn Store, request: &ExportRequest, out: &mut dyn Write) -> Result<ExportReport> {
    let base = base(workspace, request)?;
    let states = sources(store, request)?;
    let writer = Writer { base, now: workspace.now(), mappings: Mappings::load(workspace, store)? };
    let mut by_source: BTreeMap<String, Vec<Record>> = states.iter().map(|s| (s.source_id.clone(), Vec::new())).collect();
    for subject in store.subjects()? {
        for record in store.records_about(&subject)? {
            if let Some(records) = by_source.get_mut(&record.provenance.source_id) {
                records.push(record);
            }
        }
    }
    let text = |value: &Value| value.to_string();
    let mut report = ExportReport::default();
    write!(out, "{{\"@context\": {},\n\"@graph\": [", text(&writer.context()))?;
    for (i, state) in states.iter().enumerate() {
        let records = &by_source[&state.source_id];
        // The graph's name and its own facts go before what is in it.
        let head = text(&Value::Object(writer.source(state)));
        write!(out, "{}\n{}, \"@graph\": [", if i > 0 { "," } else { "" }, &head[..head.len() - 1])?;
        for (j, node) in writer.graph(records).into_iter().enumerate() {
            write!(out, "{}\n{}", if j > 0 { "," } else { "" }, text(&Value::Object(node)))?;
        }
        write!(out, "\n]}}")?;
        report.sources.insert(state.source_id.clone(), records.len());
    }
    writeln!(out, "\n]}}")?;
    Ok(report)
}

/// `1 fact`, `2 facts`.
pub(crate) fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// What an export in `standard` could not say, a sentence each.
pub(crate) struct Lost<'a> {
    pub standard: &'a str,
    pub conflicts: &'a [crate::rdf::LeftOut],
    pub own_words: &'a BTreeMap<String, usize>,
    pub plainer: usize,
    pub not_now: usize,
    pub proposals: usize,
}

/// `grain 2, has_column 1`
pub(crate) fn by_word(words: &BTreeMap<String, usize>) -> String {
    words.iter().map(|(p, n)| format!("{} {n}", crate::compact::predicate(p))).collect::<Vec<_>>().join(", ")
}

impl Lost<'_> {
    pub fn sentences(&self) -> Vec<String> {
        let (standard, facts) = (self.standard, |n| count(n, "fact"));
        let mut out = Vec::new();
        for c in self.conflicts {
            let said = c.written.as_ref().map_or("neither side is written".to_string(), |w| format!("`{w}` is written"));
            let others: Vec<String> = c.left_out.iter().map(|v| format!("`{v}`")).collect();
            out.push(format!("sources disagree on {} of {}: {said}, without {}.", crate::compact::predicate(&c.predicate), c.id, others.join(" or ")));
        }
        if !self.own_words.is_empty() {
            out.push(format!("{standard} has no word for {}: written in your own, which other tools may pass over.", by_word(self.own_words)));
        }
        if self.plainer > 0 {
            out.push(format!("wrote {} without their dates or details, which {standard} has no place for.", facts(self.plainer)));
        }
        if self.not_now > 0 {
            out.push(format!("left out {} that have ended or not begun.", facts(self.not_now)));
        }
        if self.proposals > 0 {
            out.push(format!("left out {} nobody has accepted yet.", facts(self.proposals)));
        }
        out
    }
}

// ---- Reading it back ----

/// The sources and records of a file that [`jsonld`] wrote, from its statements.
/// It reads the file as Teialo writes it, not any JSON-LD: a program that
/// writes the same graph in another form is for a source kind to read.
pub(crate) fn read(text: &str) -> std::result::Result<BTreeMap<String, (SourceState, Vec<Record>)>, String> {
    let file: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let not_ours = || "it is not a JSON-LD file that Teialo wrote".to_string();
    let prefix = |name: &str| file["@context"].get(name);
    let base = prefix("id").and_then(|p| p["@id"].as_str()).ok_or_else(not_ours)?;
    let under = |path: &str| prefix(path).and_then(|p| p["@id"].as_str()) == Some(&format!("{base}{path}/"));
    let same = |name: &str, iri: &str| prefix(name).and_then(Value::as_str) == Some(iri);
    if !(same("teialo", NS) && same("rdf", RDF) && same("xsd", XSD) && under("source") && under("claim") && under("agent")) {
        return Err(not_ours());
    }
    let mut out = BTreeMap::new();
    for graph in file["@graph"].as_array().ok_or_else(not_ours)? {
        let id = named(graph, "source:").ok_or_else(not_ours)?;
        let problem = |what: String| format!("source `{id}`: {what}");
        let layer = serde_json::from_value(graph["teialo:layer"].clone()).map_err(|e| problem(e.to_string()))?;
        let mut records = Vec::new();
        for node in graph["@graph"].as_array().ok_or_else(not_ours)?.iter().filter(|n| n["@type"] == "rdf:Statement") {
            let record = statement(node, &id, layer).ok_or_else(|| problem(format!("cannot read the statement {}", node["@id"])))?;
            // The id is made from what the fact says, so this finds one that was changed.
            if named(node, "claim:").as_deref() != Some(&record.claim.id()) {
                return Err(problem(format!("the statement {} was changed after it was exported", node["@id"])));
            }
            records.push(record);
        }
        let state = SourceState {
            source_id: id.clone(),
            kind: plain_text(&graph["teialo:kind"]).ok_or_else(not_ours)?,
            layer,
            version: plain_text(&graph["teialo:version"]),
            synced_at: plain_text(&graph["prov:generatedAtTime"]).ok_or_else(not_ours)?,
            record_count: records.len(),
        };
        if out.insert(id.clone(), (state, records)).is_some() {
            return Err(format!("source `{id}` is in it twice"));
        }
    }
    Ok(out)
}

/// What a node's `@id` names, under a prefix.
fn named(node: &Value, prefix: &str) -> Option<String> {
    id_under(prefix, node["@id"].as_str()?)
}

/// A text or a date, whether or not it was given a type.
fn plain_text(value: &Value) -> Option<String> {
    value.as_str().or_else(|| value["@value"].as_str()).map(str::to_string)
}

fn statement(node: &Value, source: &str, layer: teialo_core::Layer) -> Option<Record> {
    let id = |node: &Value| {
        let iri = node["@id"].as_str()?;
        match iri.strip_prefix("teialo:") {
            Some(_) => id_under("teialo:", iri).map(|term| format!("onto:{term}")),
            None if iri.starts_with("id:") => id_under("id:", iri),
            None => Some(iri.to_string()),
        }
    };
    let text = |name: &str| match node.get(name) {
        None => Some(None),
        Some(value) => plain_text(value).map(Some),
    };
    let object = &node["rdf:object"];
    let object = match object.get("@value").and_then(Value::as_str) {
        Some(value) => Object::Literal(serde_json::from_str(value).ok()?),
        None if object.is_string() => Object::Literal(object.clone()),
        None => Object::Entity(id(object)?),
    };
    let derived = node.get("prov:wasDerivedFrom").and_then(Value::as_array);
    Some(Record {
        claim: Claim {
            subject: id(&node["rdf:subject"])?,
            predicate: id(&node["rdf:predicate"])?,
            object,
            qualifiers: text("teialo:qualifiers")?.map_or(Some(BTreeMap::new()), |q| serde_json::from_str(&q).ok())?,
            valid: Validity { from: text("teialo:valid_from")?, until: text("teialo:valid_until")? },
        },
        provenance: Provenance {
            source_id: source.to_string(),
            layer,
            authority: serde_json::from_value(node["teialo:authority"].clone()).ok()?,
            locator: text("teialo:locator")?,
            source_version: text("teialo:source_version")?,
            retrieved_at: text("teialo:retrieved_at")?,
            rationale: text("teialo:rationale")?,
            attributed_to: match node.get("prov:wasAttributedTo") {
                Some(agent) => Some(named(agent, "agent:")?),
                None => None,
            },
            derived_from: derived.into_iter().flatten().map(|d| named(d, "claim:")).collect::<Option<_>>()?,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_and_bases_are_checked() {
        for good in ["skos:broader", "dcat:Dataset", "https://example.com/terms#owner"] {
            assert!(check_term(good).is_ok(), "{good}");
        }
        for bad in ["broader", "foo:bar", "skos:", "skos:a b", "https://", "https://exa mple.com/x", "https://a/%zz", "javascript:alert(1)"] {
            assert!(check_term(bad).is_err(), "{bad}");
        }
        for good in [DEFAULT_BASE, "https://data.example.com/ontology/", "http://localhost:8080/o#"] {
            assert!(check_base(good).is_ok(), "{good}");
        }
        for bad in ["", "urn:", "https://data.example.com/ontology", "ontology/", "https://a:b/"] {
            assert!(check_base(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn dates_are_typed_only_when_xml_schema_can_read_them() {
        let datatype = |text: &str| moment(text).get("@type").and_then(Value::as_str).map(str::to_string);
        for (text, expected) in [
            ("2026-01-31", Some("xsd:date")),
            ("2026-01-31T09:00:00Z", Some("xsd:dateTime")),
            ("2026-01-31T09:00:00.123+02:00", Some("xsd:dateTime")),
            ("2026-01-31T09:00:00", Some("xsd:dateTime")),
            ("2026-01-31T09:00", None),
            ("2026-01-31T09:00:00+0200", None),
            ("2026-01-31T09:00:00+23:00", None),
            ("2026-01", None),
            ("someday", None),
        ] {
            assert_eq!(datatype(text).as_deref(), expected, "{text}");
        }
    }
}
