//! The links as SSSOM/TSV.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use teialo_core::{Authority, EntityView, Record, vocab};
use teialo_store::Store;

use super::{BUILT_IN, BY_HAND, CONFIDENCE, DATE, JUSTIFICATION, SssomReport, UNSPECIFIED};
use crate::behaviours::Behaviours;
use crate::export::{self, ExportRequest, Mappings};
use crate::links::Links;
use crate::workspace::{Result, Workspace};

/// In the order of the standard's table of slots.
const COLUMNS: [&str; 13] = [
    "subject_id",
    "subject_label",
    "predicate_id",
    "object_id",
    "object_label",
    "mapping_justification",
    "author_label",
    "reviewer_label",
    "subject_source",
    "object_source",
    "mapping_date",
    "confidence",
    "comment",
];
/// What SSSOM has a file say that has no licence.
const NO_LICENSE: &str = "https://w3id.org/sssom/license/unspecified";

/// Write the links that hold now, with who made them and why.
pub(crate) fn tsv(workspace: &Workspace, store: &dyn Store, request: &ExportRequest, out: &mut dyn Write) -> Result<SssomReport> {
    let base = export::base(workspace, request)?;
    let sources: BTreeSet<String> = export::sources(store, request)?.into_iter().map(|s| s.source_id).collect();
    let now = workspace.now();
    let links = Links::load(store, &Behaviours::load(workspace, store)?, &now)?;
    let mappings = Mappings::load(workspace, store)?;
    let (schema, resolver) = (workspace.schema(store)?, workspace.resolver(Some(now.clone())));
    let view = |id: &str| -> Result<EntityView> { Ok(resolver.resolve_entity(id, &store.records_about(id)?, &schema)) };

    let mut report = SssomReport { unlicensed: workspace.config.export.license.is_none(), ..SssomReport::default() };
    // Every address first: a short name needs to know which prefixes there are.
    let mut rows: Vec<[Cell; COLUMNS.len()]> = Vec::new();
    for id in store.subjects()? {
        for Record { claim, provenance } in store.records_about(&id)?.into_iter().filter(|r| sources.contains(&r.provenance.source_id)) {
            let Some(to) = claim.object.entity().filter(|to| *to != id) else { continue };
            // One kept under its own address was a link in the file it came from.
            let was_a_link = export::is_address(&claim.predicate) && claim.qualifiers.contains_key(JUSTIFICATION);
            if links.kind_of(&claim.predicate).is_none() && !was_a_link {
                continue;
            }
            if provenance.authority == Authority::Proposed {
                report.proposals += 1;
                continue;
            }
            if !claim.valid.holds_at(&now) {
                report.not_now += 1;
                continue;
            }
            let predicate = match mappings.terms.get(&claim.predicate) {
                Some(term) => export::expand(term),
                None => {
                    if !was_a_link {
                        *report.own_words.entry(claim.predicate.clone()).or_default() += 1;
                    }
                    export::iri(&base, &claim.predicate)
                }
            };
            let text = |name: &str| claim.qualifiers.get(name).map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string));
            let carried = [CONFIDENCE, JUSTIFICATION, DATE];
            report.plainer += usize::from(!claim.valid.is_open() || claim.qualifiers.keys().any(|q| !carried.contains(&q.as_str())));
            let (from, other) = (view(&id)?, view(to)?);
            report.broken += usize::from([&id, to].into_iter().any(|end| links.is_missing(store, end).unwrap_or(false)));
            let glossary = |view: &EntityView| links.held_in(view).map_or(Cell::Empty, |g| Cell::Name(export::iri(&base, g)));
            let label = |view: &EntityView| view.text(vocab::LABEL).map_or(Cell::Empty, |l| Cell::Text(l.to_string()));
            let person = provenance.attributed_to.as_deref().map_or(Cell::Empty, |by| Cell::Text(by.replace('\\', "\\\\").replace('|', "\\|")));
            let reviewed = provenance.authority == Authority::Reviewed;
            let by_a_person = reviewed || provenance.authority == Authority::Declared;
            let justification =
                text(JUSTIFICATION).filter(|j| j.starts_with("semapv:")).unwrap_or_else(|| (if by_a_person { BY_HAND } else { UNSPECIFIED }).into());
            rows.push([
                Cell::Name(export::iri(&base, &id)),
                label(&from),
                Cell::Name(predicate),
                Cell::Name(export::iri(&base, to)),
                label(&other),
                Cell::Text(justification),
                if reviewed { Cell::Empty } else { person.clone() },
                if reviewed { person } else { Cell::Empty },
                glossary(&from),
                glossary(&other),
                text(DATE).map_or(Cell::Empty, Cell::Text),
                text(CONFIDENCE).map_or(Cell::Empty, Cell::Text),
                provenance.rationale.map_or(Cell::Empty, Cell::Text),
            ]);
        }
    }

    let prefixes = Prefixes::of(&base, rows.iter().flatten().filter_map(|c| if let Cell::Name(iri) = c { Some(iri.as_str()) } else { None }));
    let mut lines: Vec<[String; COLUMNS.len()]> = rows.into_iter().map(|row| row.map(|cell| prefixes.write(cell))).collect();
    lines.sort();
    lines.dedup();
    report.links = lines.len();
    // An empty column says nothing, but the standard needs these.
    let shown: Vec<usize> = (0..COLUMNS.len()).filter(|i| [0, 2, 3, 5].contains(i) || lines.iter().any(|l| !l[*i].is_empty())).collect();

    let quoted = |text: &str| serde_json::Value::from(text).to_string();
    if !prefixes.named.is_empty() {
        writeln!(out, "#curie_map:")?;
    }
    for (iri, prefix) in prefixes.named.iter().map(|(iri, prefix)| (prefix, iri)).collect::<BTreeMap<_, _>>().into_iter().map(|(p, i)| (i, p)) {
        writeln!(out, "#  {prefix}: {}", quoted(iri))?;
    }
    writeln!(out, "#mapping_set_id: {}", quoted(&format!("{base}mapping-set/links")))?;
    writeln!(out, "#license: {}", quoted(workspace.config.export.license.as_deref().unwrap_or(NO_LICENSE)))?;
    writeln!(out, "{}", shown.iter().map(|i| COLUMNS[*i]).collect::<Vec<_>>().join("\t"))?;
    for line in lines {
        writeln!(out, "{}", shown.iter().map(|i| line[*i].as_str()).collect::<Vec<_>>().join("\t"))?;
    }
    Ok(report)
}

#[derive(Clone, Debug)]
enum Cell {
    Empty,
    /// An address, to write as a short name.
    Name(String),
    Text(String),
}

struct Prefixes {
    /// Start of an address → its prefix.
    named: BTreeMap<String, String>,
    base: String,
}

impl Prefixes {
    fn of<'a>(base: &str, addresses: impl Iterator<Item = &'a str>) -> Self {
        let mut starts: BTreeSet<&str> = addresses.map(|iri| split(base, iri).0).collect();
        starts.retain(|start| !BUILT_IN.iter().any(|(_, iri)| iri == start));
        let own = starts.take(base).map(|start| (start.to_string(), "own".to_string()));
        let named = own.into_iter().chain(starts.iter().enumerate().map(|(i, start)| (start.to_string(), format!("ns{}", i + 1)))).collect();
        Self { named, base: base.into() }
    }

    fn write(&self, cell: Cell) -> String {
        let text = match cell {
            Cell::Empty => return String::new(),
            Cell::Text(text) => text,
            Cell::Name(iri) => {
                let (start, name) = split(&self.base, &iri);
                let standard = BUILT_IN.iter().find(|(_, iri)| *iri == start).map(|(prefix, _)| *prefix);
                format!("{}:{name}", standard.or(self.named.get(start).map(String::as_str)).expect("collected above"))
            }
        };
        if text.contains(['"', '\t', '\n', '\r']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text }
    }
}

/// An address as what others share with it, and its own name.
fn split<'a>(base: &str, iri: &'a str) -> (&'a str, &'a str) {
    if iri.len() > base.len() && iri.starts_with(base) {
        return iri.split_at(base.len());
    }
    // The last mark that has something after it.
    let at = iri.trim_end_matches(['#', '/', ':']).rfind(['#', '/', ':']).map_or(0, |at| at + 1);
    iri.split_at(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_split_where_a_name_starts() {
        let base = "https://a.example/o/";
        assert_eq!(split(base, "https://a.example/o/concept:x"), (base, "concept:x"));
        assert_eq!(split(base, "https://b.example/t#revenue"), ("https://b.example/t#", "revenue"));
        assert_eq!(split(base, "https://b.example/t/revenue/"), ("https://b.example/t/", "revenue/"));
        assert_eq!(split(base, "urn:isbn:123"), ("urn:isbn:", "123"));
    }
}
