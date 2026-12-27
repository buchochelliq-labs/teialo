//! The glossary as SKOS, in Turtle.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use serde_json::Value;
use teialo_core::{Authority, ConflictStatus, EntityView, Object, vocab};
use teialo_store::Store;

use super::{LeftOut, SKOS, SkosReport, short};
use crate::compact;
use crate::export::{self, ExportRequest, Mappings, STANDARDS};
use crate::workspace::{Result, Workspace};

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XSD: &str = "http://www.w3.org/2001/XMLSchema#";

/// Write the terms and glossaries of `store` as they are answered now, and the
/// things from other glossaries' files that they lead to.
pub(crate) fn turtle(workspace: &Workspace, store: &dyn Store, request: &ExportRequest, out: &mut dyn Write) -> Result<SkosReport> {
    let base = export::base(workspace, request)?;
    let sources: BTreeSet<String> = export::sources(store, request)?.into_iter().map(|s| s.source_id).collect();
    let now = workspace.now();
    let (schema, resolver, mappings) = (workspace.schema(store)?, workspace.resolver(Some(now.clone())), Mappings::load(workspace, store)?);
    let writer = Writer { base, mappings, broader_types: broader_types(store, &now)? };

    let mut report = SkosReport::default();
    let mut views: BTreeMap<String, EntityView> = BTreeMap::new();
    for id in store.subjects()? {
        let mut records = store.records_about(&id)?;
        records.retain(|r| sources.contains(&r.provenance.source_id));
        views.insert(id.clone(), resolver.resolve_entity(&id, &records, &schema));
    }
    // The glossary, then what it leads to outside this workspace's own things.
    let mut wanted: BTreeSet<&str> = BTreeSet::new();
    let mut next: Vec<&str> = Vec::new();
    for (id, view) in &views {
        let standard = writer.standard_types(view);
        report.terms += usize::from(standard.contains(&format!("{SKOS}Concept")));
        report.glossaries += usize::from(standard.contains(&format!("{SKOS}ConceptScheme")));
        if standard.iter().any(|term| term.starts_with(SKOS)) {
            next.push(id);
        }
    }
    while let Some(id) = next.pop() {
        if wanted.insert(id) {
            let links = views[id].properties.iter().flat_map(|p| &p.values).filter_map(|v| v.object.entity());
            next.extend(links.filter(|to| export::is_address(to)).filter_map(|to| views.get_key_value(to)).map(|(to, _)| to.as_str()));
        }
    }

    for (prefix, iri) in STANDARDS {
        writeln!(out, "@prefix {prefix}: <{iri}> .")?;
    }
    writeln!(out, "@prefix xsd: <{XSD}> .")?;
    for id in wanted {
        for record in store.records_about(id)?.iter().filter(|r| sources.contains(&r.provenance.source_id)) {
            if record.provenance.authority == Authority::Proposed {
                report.proposals += 1;
            } else if !record.claim.valid.holds_at(&now) {
                report.not_now += 1;
            }
        }
        let lines = writer.node(&views[id], &mut report);
        if !lines.is_empty() {
            writeln!(out, "\n{}\n    {} .", writer.name(id), lines.join(" ;\n    "))?;
        }
    }
    Ok(report)
}

/// Type → the types it is directly a kind of at `now`.
fn broader_types(store: &dyn Store, now: &str) -> Result<BTreeMap<String, Vec<String>>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for record in store.records_with_predicate(vocab::SUBTYPE_OF)? {
        let holds = record.provenance.authority != Authority::Proposed && record.claim.valid.holds_at(now);
        if let (Some(broader), true) = (record.claim.object.entity(), holds) {
            out.entry(record.claim.subject.clone()).or_default().push(broader.to_string());
        }
    }
    Ok(out)
}

struct Writer {
    base: String,
    mappings: Mappings,
    broader_types: BTreeMap<String, Vec<String>>,
}

impl Writer {
    fn name(&self, id: &str) -> String {
        format!("<{}>", export::iri(&self.base, id))
    }

    /// The standard's address for a type or predicate, if a pack gives one.
    fn standard(&self, id: &str) -> Option<String> {
        self.mappings.terms.get(id).map(|term| export::expand(term))
    }

    /// Addresses of the standard types an entity has, by its types and what
    /// those are kinds of.
    fn standard_types(&self, view: &EntityView) -> BTreeSet<String> {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut next = view.entities(vocab::TYPE);
        while let Some(id) = next.pop() {
            if seen.insert(id) {
                next.extend(self.broader_types.get(id).into_iter().flatten().map(String::as_str));
            }
        }
        seen.into_iter().filter_map(|id| self.standard(id).or_else(|| id.starts_with(SKOS).then(|| id.to_string()))).collect()
    }

    fn node(&self, view: &EntityView, report: &mut SkosReport) -> Vec<String> {
        let mut lines: Vec<(String, Vec<String>)> = Vec::new();
        let mut types: Vec<String> = self.standard_types(view).iter().map(|t| term(t)).collect();
        // A type that is not a standard's own says more than the standard does.
        types.extend(view.entities(vocab::TYPE).into_iter().filter(|id| self.standard(id).is_none() && !id.starts_with(SKOS)).map(|id| self.name(id)));
        report.facts += types.len();
        if !types.is_empty() {
            lines.push(("a".into(), types));
        }
        let label = view.text(vocab::LABEL);
        for property in &view.properties {
            let mut values = property.values.clone();
            if let Some(conflict) = &property.conflict {
                // A term needs a name to be found by; for the rest, saying
                // neither is better than choosing for the team.
                if conflict.status == ConflictStatus::Unresolved && property.predicate == vocab::LABEL {
                    values.extend(conflict.candidates.first().cloned());
                }
                report.conflicts.push(LeftOut {
                    id: view.id.clone(),
                    predicate: property.predicate.clone(),
                    written: values.first().map(|v| compact::object(&v.object)),
                    left_out: conflict.candidates.iter().filter(|c| !values.contains(c)).map(|c| compact::object(&c.object)).collect(),
                });
            }
            for value in values {
                let is_text = value.object.as_text().is_some();
                let predicate = property.predicate.as_str();
                let standard = match predicate {
                    vocab::TYPE => continue,
                    // In SKOS a name is preferred or alternative, never both.
                    vocab::ALIAS | vocab::HIDDEN_ALIAS if value.object.as_text() == label => continue,
                    vocab::LABEL if is_text => Some(format!("{SKOS}prefLabel")),
                    vocab::ALIAS if is_text => Some(format!("{SKOS}altLabel")),
                    vocab::HIDDEN_ALIAS if is_text => Some(format!("{SKOS}hiddenLabel")),
                    vocab::DEFINITION if is_text => Some(format!("{SKOS}definition")),
                    // A term for a link says nothing true of a text, nor the other way.
                    _ => self.standard(predicate).filter(|_| self.mappings.literal.contains(predicate) == value.object.entity().is_none()),
                };
                let name = match standard {
                    Some(standard) => term(&standard),
                    None => {
                        if !export::is_address(predicate) {
                            *report.own_words.entry(predicate.to_string()).or_default() += 1;
                        }
                        term(&export::iri(&self.base, predicate))
                    }
                };
                report.plainer += usize::from(!value.qualifiers.is_empty() || !value.valid.is_open());
                let object = match &value.object {
                    Object::Entity(id) => self.name(id),
                    Object::Literal(value) => literal(value),
                };
                match lines.iter_mut().find(|(known, _)| *known == name) {
                    Some((_, objects)) if objects.contains(&object) => continue,
                    Some((_, objects)) => objects.push(object),
                    None => lines.push((name, vec![object])),
                }
                report.facts += 1;
            }
        }
        // Names and meaning first, for people who read the file.
        let first = ["a", "skos:prefLabel", "skos:altLabel", "skos:hiddenLabel", "skos:definition"];
        lines.sort_by_key(|(name, _)| first.iter().position(|f| f == name).unwrap_or(first.len()));
        lines.into_iter().map(|(name, objects)| format!("{name} {}", objects.join(", "))).collect()
    }
}

/// A standard's address with its prefix where Turtle can read it, or whole.
fn term(iri: &str) -> String {
    let short = short(iri);
    let plain = short.split_once(':').is_some_and(|(_, name)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    });
    if short != iri && plain { short } else { format!("<{iri}>") }
}

fn literal(value: &Value) -> String {
    let typed = |datatype: &str| format!("{}^^{datatype}", quoted(&value.to_string()));
    match value {
        Value::String(text) => quoted(text),
        Value::Bool(_) => typed("xsd:boolean"),
        Value::Number(n) if n.is_i64() || n.is_u64() => typed("xsd:integer"),
        Value::Number(_) => typed("xsd:double"),
        Value::Null | Value::Array(_) | Value::Object(_) => typed(&format!("<{RDF}JSON>")),
    }
}

fn quoted(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
