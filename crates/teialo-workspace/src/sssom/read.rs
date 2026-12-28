//! `kind = "sssom"`: links between terms, read from an SSSOM/TSV file.
//!
//! A term is named by its address, as in a glossary read from SKOS, so a link
//! finds the terms it is about whichever source describes them. A link that a
//! tool made and no person has looked at is `inferred`: it is shown as
//! unconfirmed, and carries nothing over.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::Value;
use teialo_core::digest::hex_sha256;
use teialo_core::{Authority, Claim, Page, Provenance, Record, Source, SourceError, SourceInfo, vocab};

use super::{BUILT_IN, BY_HAND, CONFIDENCE, DATE, JUSTIFICATION, REVIEWED};
use crate::behaviours::Behaviours;
use crate::export::{self, Mappings, NS};
use crate::kinds::{ConfiguredSource, SourceContext, SourceKind, settings};
use crate::links::Links;
use crate::workspace::Result;

pub(crate) struct SssomKind;

impl SourceKind for SssomKind {
    fn name(&self) -> &str {
        "sssom"
    }

    fn configure(&self, table: &toml::Table) -> std::result::Result<Box<dyn ConfiguredSource>, String> {
        Ok(Box::new(settings::<Sssom>(table)?))
    }
}

/// A file of links, relative to the workspace root.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sssom {
    path: String,
    /// Where the metadata is in a file of its own (`.sssom.yml`).
    metadata: Option<String>,
    /// How sure the links are that a person made or reviewed.
    #[serde(default = "declared")]
    authority: Authority,
}

fn declared() -> Authority {
    Authority::Declared
}

impl ConfiguredSource for Sssom {
    fn open(&self, cx: &SourceContext) -> Result<Box<dyn Source>> {
        let links = Links::load(cx.store, &Behaviours::load(cx.workspace, cx.store)?, &cx.workspace.now())?;
        let mappings = Mappings::load(cx.workspace, cx.store)?;
        let mut predicates: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (id, term) in mappings.terms.iter().filter(|(id, _)| !mappings.types.contains(*id) && !mappings.literal.contains(*id)) {
            predicates.entry(export::expand(term)).or_default().push(id.clone());
        }
        // Where the packs have several words for a term, the one for links is meant.
        for ids in predicates.values_mut().filter(|ids| ids.len() > 1) {
            if ids.iter().any(|id| links.kind_of(id).is_some()) {
                ids.retain(|id| links.kind_of(id).is_some());
            }
        }
        let words = Words { base: export::base(cx.workspace, &Default::default())?, predicates };
        Ok(Box::new(SssomSource {
            info: cx.info.clone(),
            file: cx.resolve_path(&self.path),
            metadata: self.metadata.as_ref().map(|path| cx.resolve_path(path)),
            config: self.clone(),
            words,
        }))
    }

    fn own_access(&self) -> bool {
        false
    }

    fn after_vocabulary(&self) -> bool {
        true
    }
}

struct Words {
    base: String,
    /// Address of a standard's term → the packs' relationships for it.
    predicates: BTreeMap<String, Vec<String>>,
}

impl Words {
    /// The id of what `iri` names, as for a glossary read from SKOS.
    fn id(&self, iri: &str) -> Option<String> {
        match export::id_under(&self.base, iri) {
            Some(own) => Some(own).filter(|id| !id.starts_with("onto:")),
            None => (export::is_address(iri) && !iri.starts_with(NS)).then(|| iri.to_string()),
        }
    }
}

struct SssomSource {
    info: SourceInfo,
    file: std::path::PathBuf,
    metadata: Option<std::path::PathBuf>,
    config: Sssom,
    words: Words,
}

impl Source for SssomSource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    fn fetch(&self, _cursor: Option<&str>) -> std::result::Result<Page, SourceError> {
        let source_id = || self.info.id.clone();
        let read = |file: &std::path::Path, named: &str| {
            std::fs::read(file).map_err(|e| SourceError::Unavailable { source_id: source_id(), message: format!("{named}: {e}") })
        };
        let path = &self.config.path;
        let mut bytes = read(&self.file, path)?;
        let metadata = match (&self.metadata, &self.config.metadata) {
            (Some(file), Some(named)) => Some(read(file, named)?),
            _ => None,
        };
        let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).map_err(|_| "it is not UTF-8 text, which SSSOM has to be".to_string());
        let links = text(&bytes)
            .and_then(|file| Ok((file, metadata.as_deref().map(text).transpose()?)))
            .and_then(|(file, metadata)| read_set(&self.words, &file, metadata.as_deref()))
            .map_err(|e| SourceError::Invalid { source_id: source_id(), message: format!("{path}: {e}") })?;
        bytes.extend(metadata.unwrap_or_default());
        let records = links.links.into_iter().map(|link| Record {
            provenance: Provenance {
                locator: link.line.map(|line| format!("{path}:{line}")).or_else(|| Some(path.clone())),
                attributed_to: link.by,
                rationale: link.why,
                ..Provenance::new(&self.info.id, self.info.layer, if link.by_a_person { self.config.authority } else { Authority::Inferred })
            },
            claim: link.claim,
        });
        Ok(Page { records: records.collect(), version: Some(format!("sha256:{}", hex_sha256(&bytes))), notes: links.notes, ..Page::default() })
    }
}

struct Read {
    claim: Claim,
    line: Option<usize>,
    by: Option<String>,
    why: Option<String>,
    by_a_person: bool,
}

#[derive(Default)]
struct Set {
    links: Vec<Read>,
    /// What the person syncing should know.
    notes: Vec<String>,
}

/// Columns whose content is read.
const READ: &[&str] = &[
    "subject_id",
    "predicate_id",
    "object_id",
    "predicate_modifier",
    "mapping_justification",
    "author_id",
    "author_label",
    "reviewer_id",
    "reviewer_label",
    "creator_id",
    "creator_label",
    "confidence",
    "mapping_date",
    "comment",
    "subject_type",
    "object_type",
];
/// A term's name and glossary come from the source that describes it.
const OF_THE_TERM: &[&str] = &["subject_label", "object_label", "subject_source", "object_source"];

fn read_set(words: &Words, file: &str, metadata: Option<&str>) -> std::result::Result<Set, String> {
    let file = file.strip_prefix('\u{feff}').unwrap_or(file);
    let commented = file.split_inclusive('\n').take_while(|line| line.starts_with('#')).map(str::len).sum();
    let (head, table) = file.split_at(commented);
    let embedded: String = head.split_inclusive('\n').map(|line| &line[1..]).collect();
    let metadata = if metadata.is_some() { metadata.unwrap_or_default() } else { &embedded };
    // YAML with nothing in it is null.
    let metadata: Option<BTreeMap<String, Value>> = serde_norway::from_str(metadata).map_err(|e| format!("its metadata is not the YAML it should be: {e}"))?;
    let metadata = metadata.unwrap_or_default();
    let prefixes = prefixes(metadata.get("curie_map"))?;

    let mut rows = rows(table, head.matches('\n').count() + 1)?.into_iter();
    let (_, columns) = rows.next().ok_or("it has no table of links")?;
    for needed in ["subject_id", "predicate_id", "object_id", "mapping_justification"] {
        if !columns.iter().any(|c| c == needed) {
            return Err(format!("it has no `{needed}` column, so it is not a table of links in SSSOM"));
        }
    }

    let mut out = Set::default();
    let mut left_out: BTreeMap<&str, usize> = BTreeMap::new();
    let mut details: BTreeMap<String, usize> = BTreeMap::new();
    let mut kept: BTreeMap<String, usize> = BTreeMap::new();
    let mut unclear: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut whole_addresses = 0;
    for (line, cells) in rows {
        if cells.iter().all(|c| c.is_empty()) {
            continue;
        }
        if cells.len() > columns.len() {
            return Err(format!("line {line} has {} cells and the table has {} columns", cells.len(), columns.len()));
        }
        let row: BTreeMap<&str, &str> = columns.iter().map(String::as_str).zip(cells.iter().map(|c| c.trim())).filter(|(_, c)| !c.is_empty()).collect();
        let cell = |name: &str| row.get(name).copied();
        if cell("predicate_modifier").is_some() {
            *left_out.entry("rows that say two terms do not match").or_default() += 1;
            continue;
        }
        if ["subject_type", "object_type"].iter().any(|t| cell(t).is_some_and(|t| t == "rdfs literal" || t == "rdfs:Literal")) {
            *left_out.entry("rows to a text and not a term").or_default() += 1;
            continue;
        }
        let mut address = |name: &str| -> std::result::Result<Option<String>, String> {
            let Some(text) = cell(name) else { return Ok(None) };
            whole_addresses += usize::from(export::is_web_address(text));
            expand(&prefixes, text).map(Some).map_err(|e| format!("line {line}: {e}"))
        };
        let (Some(subject), Some(predicate), Some(object), Some(justification)) =
            (address("subject_id")?, address("predicate_id")?, address("object_id")?, address("mapping_justification")?)
        else {
            *left_out.entry("rows without one of the two terms, the kind of link or its justification").or_default() += 1;
            continue;
        };
        if [&subject, &object].iter().any(|iri| iri.strip_prefix("https://w3id.org/sssom/") == Some("NoTermFound")) {
            *left_out.entry("rows that say no matching term was found").or_default() += 1;
            continue;
        }
        let (Some(from), Some(to), Some(own_predicate)) = (words.id(&subject), words.id(&object), words.id(&predicate)) else {
            *left_out.entry("rows whose address is not a web address or a URN, or is one of Teialo's own").or_default() += 1;
            continue;
        };
        if from == to {
            *left_out.entry("rows from a term to itself").or_default() += 1;
            continue;
        }
        let word = match words.predicates.get(&predicate).map(Vec::as_slice) {
            Some([one]) => one.clone(),
            several => {
                match several {
                    Some(several) => _ = unclear.insert(shorten(&prefixes, &predicate), several.to_vec()),
                    None if own_predicate == predicate => *kept.entry(shorten(&prefixes, &predicate)).or_default() += 1,
                    None => {}
                }
                own_predicate
            }
        };
        if export::is_address(&word) {
            // Any number of them, as for one kept from SKOS.
            for claim in [Claim::relation(&word, vocab::TYPE, vocab::PREDICATE_TYPE), Claim::literal(&word, vocab::CARDINALITY, "many")] {
                if !out.links.iter().any(|l| l.claim == claim) {
                    out.links.push(Read { claim, line: None, by: None, why: None, by_a_person: true });
                }
            }
        }

        let mut claim = Claim::relation(&from, &word, &to);
        let justification = shorten(built_in(), &justification);
        let confidence = match cell("confidence") {
            None => None,
            Some(text) => Some(
                text.parse::<f64>()
                    .ok()
                    .filter(|c| (0.0..=1.0).contains(c))
                    .ok_or(format!("line {line}: the confidence is `{text}`, not a number from 0 to 1"))?,
            ),
        };
        // Said once for the whole set, it holds for every link without its own.
        let date = cell("mapping_date").map(str::to_string).or_else(|| metadata.get("mapping_date").and_then(|d| d.as_str()).map(str::to_string));
        claim.qualifiers.extend(confidence.map(|c| (CONFIDENCE.to_string(), Value::from(c))));
        claim.qualifiers.extend(date.map(|d| (DATE.to_string(), Value::from(d))));
        claim.qualifiers.insert(JUSTIFICATION.into(), Value::from(justification.clone()));
        let people = |role: &str| {
            let named = cell(&format!("{role}_label")).or_else(|| cell(&format!("{role}_id")))?;
            Some(several(named).join(", "))
        };
        let (reviewer, author) = (people("reviewer"), people("author").or_else(|| people("creator")));
        if reviewer.is_some() && author.is_some() {
            *details.entry("author".into()).or_default() += 1;
        }
        let by_a_person = reviewer.is_some() || justification == BY_HAND || justification == REVIEWED;
        for (name, _) in row.iter().filter(|(name, _)| !READ.contains(name) && !OF_THE_TERM.contains(name)) {
            *details.entry(name.to_string()).or_default() += 1;
        }
        out.links.push(Read { claim, line: Some(line), by: reviewer.or(author), why: cell("comment").map(str::to_string), by_a_person });
    }

    let list = |counts: BTreeMap<String, usize>| counts.into_iter().map(|(name, n)| format!("{name} {n}")).collect::<Vec<_>>().join(", ");
    let guesses = out.links.iter().filter(|l| !l.by_a_person).count();
    if guesses > 0 {
        out.notes.push(format!(
            "{} made by a tool, and no person is named as having reviewed them: shown as unconfirmed.",
            if guesses == 1 { "1 link was".into() } else { format!("{guesses} links were") }
        ));
    }
    for (what, n) in left_out {
        out.notes.push(format!("left out {what}: {n}."));
    }
    for (iri, words) in unclear {
        out.notes.push(format!(
            "your packs have {} for `{iri}`, so it keeps its address.",
            words.iter().map(|w| format!("`{w}`")).collect::<Vec<_>>().join(" and ")
        ));
    }
    if !kept.is_empty() {
        out.notes.push(format!("kept under their own address, as your packs have no word for them: {}.", list(kept)));
    }
    if !details.is_empty() {
        out.notes.push(format!("left out details that Teialo has no place for: {}.", list(details)));
    }
    if whole_addresses > 0 {
        out.notes.push("it has whole addresses where the standard asks for short names (`prefix:name`); other tools may refuse it.".into());
    }
    if let Some(license) = metadata.get("license").and_then(|l| l.as_str()) {
        out.notes.push(format!("its licence is {license}; Teialo does not keep that with each link."));
    }
    Ok(out)
}

fn built_in() -> &'static BTreeMap<String, String> {
    static PREFIXES: std::sync::OnceLock<BTreeMap<String, String>> = std::sync::OnceLock::new();
    PREFIXES.get_or_init(|| BUILT_IN.iter().map(|(prefix, iri)| (prefix.to_string(), iri.to_string())).collect())
}

/// The file's prefixes with those every file has.
fn prefixes(declared: Option<&Value>) -> std::result::Result<BTreeMap<String, String>, String> {
    let mut out = built_in().clone();
    let declared = match declared {
        None | Some(Value::Null) => return Ok(out),
        Some(Value::Object(map)) => map,
        Some(_) => return Err("its `curie_map` is not a list of prefixes with an address each".into()),
    };
    for (prefix, iri) in declared {
        let iri = iri.as_str().ok_or_else(|| format!("the prefix `{prefix}` has no address"))?;
        if out.insert(prefix.clone(), iri.to_string()).is_some_and(|standard| standard != iri) {
            return Err(format!("it gives the prefix `{prefix}` another address than the standard does"));
        }
    }
    Ok(out)
}

/// `skos:exactMatch` as a whole address.
fn expand(prefixes: &BTreeMap<String, String>, text: &str) -> std::result::Result<String, String> {
    if export::is_web_address(text) {
        return Ok(text.to_string());
    }
    let (prefix, name) = text.split_once(':').ok_or_else(|| format!("`{text}` is not a name such as `skos:exactMatch`"))?;
    prefixes.get(prefix).map(|iri| format!("{iri}{name}")).ok_or_else(|| format!("the prefix of `{text}` is not in the file's `curie_map`"))
}

/// The other way round, for people: with the longest address that fits.
fn shorten(prefixes: &BTreeMap<String, String>, iri: &str) -> String {
    let fits = prefixes.iter().filter_map(|(prefix, ns)| Some((ns.len(), prefix, iri.strip_prefix(ns.as_str())?)));
    fits.max().map_or_else(|| iri.to_string(), |(_, prefix, name)| format!("{prefix}:{name}"))
}

/// The values of a cell that can have several: `a|b`, where `\|` is a `|`.
fn several(cell: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = cell.chars().peekable();
    while let Some(c) = chars.next() {
        let last = out.last_mut().expect("never empty");
        match c {
            '\\' if matches!(chars.peek(), Some('|' | '\\')) => last.extend(chars.next()),
            '|' => out.push(String::new()),
            c => last.push(c),
        }
    }
    out.into_iter().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect()
}

/// The rows of a table with tabs between cells, each with the line it starts on.
/// A cell in quotation marks can have tabs, line breaks and doubled marks.
fn rows(text: &str, first_line: usize) -> std::result::Result<Vec<(usize, Vec<String>)>, String> {
    let mut rows = Vec::new();
    let (mut line, mut started) = (first_line, first_line);
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut quoted: Option<bool> = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        line += usize::from(c == '\n');
        match (c, quoted) {
            ('"', Some(true)) if chars.peek() == Some(&'"') => cell.extend(chars.next()),
            ('"', Some(true)) => quoted = Some(false),
            (c, Some(true)) => cell.push(c),
            ('"', None) if cell.is_empty() => quoted = Some(true),
            ('\r', _) if chars.peek() == Some(&'\n') => {}
            ('\t', _) => {
                row.push(std::mem::take(&mut cell));
                quoted = None;
            }
            ('\n', _) => {
                row.push(std::mem::take(&mut cell));
                quoted = None;
                rows.push((started, std::mem::take(&mut row)));
                started = line;
            }
            (c, _) => cell.push(c),
        }
    }
    if quoted == Some(true) {
        return Err(format!("the row on line {started} has a quotation mark that is never closed"));
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push((started, row));
    }
    // A blank line is not a row.
    let blank: BTreeSet<usize> = rows.iter().enumerate().filter(|(_, (_, cells))| cells.len() == 1 && cells[0].is_empty()).map(|(i, _)| i).collect();
    Ok(rows.into_iter().enumerate().filter(|(i, _)| !blank.contains(i)).map(|(_, row)| row).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_in_quotation_marks_can_have_anything() {
        let read = rows("a\tb\r\n\"x \"\"y\"\"\tz\nw\"\t5\" tall\n\nlast\t", 4).unwrap();
        let cells = |row: &[&str]| row.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        assert_eq!(read, [(4, cells(&["a", "b"])), (5, cells(&["x \"y\"\tz\nw", "5\" tall"])), (8, cells(&["last", ""]))]);
        assert!(rows("a\t\"b\n", 1).is_err());
    }

    #[test]
    fn a_cell_can_have_several_values() {
        assert_eq!(several(r"Ada | Grace|a\|b|c\\d|e\f"), ["Ada", "Grace", "a|b", r"c\d", r"e\f"]);
    }
}
