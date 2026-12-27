//! `kind = "skos"`: a glossary read from a file, in Turtle or JSON-LD.
//!
//! A term keeps its address as its id, so a term of another glossary is never
//! taken for one of the team's because their names are alike. An address under
//! this workspace's `[export] base` is one of its own ids, so its own export can
//! be edited elsewhere and read back.
//!
//! Only the file is read. Nothing in it is ever fetched.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use oxjsonld::JsonLdParser;
use oxrdf::{Literal, NamedOrBlankNode, Term, Triple};
use oxttl::TurtleParser;
use serde::Deserialize;
use serde_json::Value;
use teialo_core::digest::hex_sha256;
use teialo_core::{Authority, Claim, Object, Page, Provenance, Record, Source, SourceError, SourceInfo, vocab};

use super::{SKOS, short};
use crate::export::{self, Mappings, NS};
use crate::kinds::{ConfiguredSource, SourceContext, SourceKind, settings};
use crate::workspace::Result;

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XSD: &str = "http://www.w3.org/2001/XMLSchema#";

/// What a thing is called, best first, where it has no `skos:prefLabel`.
const NAMES: &[&str] = &["http://www.w3.org/2000/01/rdf-schema#label", "http://purl.org/dc/terms/title", "http://purl.org/dc/elements/1.1/title"];
/// The same for `skos:definition`.
const ABOUT: &str = "http://purl.org/dc/terms/description";

pub(crate) struct SkosKind;

impl SourceKind for SkosKind {
    fn name(&self) -> &str {
        "skos"
    }

    fn configure(&self, table: &toml::Table) -> std::result::Result<Box<dyn ConfiguredSource>, String> {
        let config: Skos = settings(table)?;
        config.format()?;
        for (term, id) in &config.map {
            export::check_term(term).map_err(|_| format!("`map` names `{term}`, which is neither a term such as `skos:broader` nor an https:// address"))?;
            if id.starts_with("onto:") || id.trim().is_empty() {
                return Err(format!("`map` gives `{term}` the name `{id}`; use a type or predicate of your packs"));
            }
        }
        Ok(Box::new(config))
    }
}

/// A SKOS file, relative to the workspace root.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Skos {
    path: String,
    /// The language to read, such as `en`: a term has one name in Teialo.
    language: Option<String>,
    /// Term of a standard → the type or predicate to use for it, where the
    /// packs have several or none.
    #[serde(default)]
    map: BTreeMap<String, String>,
    #[serde(default = "declared")]
    authority: Authority,
}

fn declared() -> Authority {
    Authority::Declared
}

#[derive(Clone, Copy, Debug)]
enum Format {
    /// N-Triples too, which is a part of Turtle.
    Turtle,
    JsonLd,
}

impl Skos {
    fn format(&self) -> std::result::Result<Format, String> {
        match self.path.rsplit_once('.').map(|(_, ending)| ending.to_ascii_lowercase()).as_deref() {
            Some("ttl" | "nt") => Ok(Format::Turtle),
            Some("jsonld" | "json") => Ok(Format::JsonLd),
            _ => Err(format!("`{}` is not a file Teialo can read SKOS from: it must end in .ttl or .nt (Turtle), or .jsonld or .json (JSON-LD)", self.path)),
        }
    }
}

impl ConfiguredSource for Skos {
    fn open(&self, cx: &SourceContext) -> Result<Box<dyn Source>> {
        let mappings = Mappings::load(cx.workspace, cx.store)?;
        let mut words = Words { base: export::base(cx.workspace, &Default::default())?, ..Words::default() };
        for (id, term) in &mappings.terms {
            let of = if mappings.types.contains(id) {
                &mut words.types
            } else if mappings.literal.contains(id) {
                &mut words.texts
            } else {
                &mut words.links
            };
            of.entry(export::expand(term)).or_default().push(id.clone());
        }
        for (term, id) in &self.map {
            for of in [&mut words.types, &mut words.texts, &mut words.links] {
                of.insert(export::expand(term), vec![id.clone()]);
            }
        }
        Ok(Box::new(SkosSource { info: cx.info.clone(), file: cx.resolve_path(&self.path), config: self.clone(), words }))
    }

    fn own_access(&self) -> bool {
        false
    }

    fn after_vocabulary(&self) -> bool {
        true
    }
}

/// The team's words for the terms of standards, by address.
#[derive(Default)]
struct Words {
    base: String,
    types: BTreeMap<String, Vec<String>>,
    links: BTreeMap<String, Vec<String>>,
    texts: BTreeMap<String, Vec<String>>,
}

struct SkosSource {
    info: SourceInfo,
    file: std::path::PathBuf,
    config: Skos,
    words: Words,
}

impl Source for SkosSource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    fn fetch(&self, _cursor: Option<&str>) -> std::result::Result<Page, SourceError> {
        let source_id = || self.info.id.clone();
        let path = &self.config.path;
        let bytes = std::fs::read(&self.file).map_err(|e| SourceError::Unavailable { source_id: source_id(), message: format!("{path}: {e}") })?;
        let (claims, notes) = self
            .config
            .format()
            .and_then(|format| parse(&bytes, format))
            .and_then(|triples| Glossary::read(&self.words, self.config.language.as_deref(), triples))
            .map_err(|e| SourceError::Invalid { source_id: source_id(), message: format!("{path}: {e}") })?;
        let provenance = Provenance { locator: Some(path.clone()), ..Provenance::new(&self.info.id, self.info.layer, self.config.authority) };
        let records = claims.into_iter().map(|claim| Record { claim, provenance: provenance.clone() }).collect();
        Ok(Page { records, version: Some(format!("sha256:{}", hex_sha256(&bytes))), notes, ..Page::default() })
    }
}

fn parse(bytes: &[u8], format: Format) -> std::result::Result<Vec<Triple>, String> {
    match format {
        Format::Turtle => TurtleParser::new().for_slice(bytes).collect::<std::result::Result<_, _>>().map_err(|e| e.to_string()),
        // Without a callback to load documents, the parser cannot fetch one.
        Format::JsonLd => JsonLdParser::new().for_slice(bytes).map(|quad| quad.map(Triple::from)).collect::<std::result::Result<_, _>>().map_err(|e| {
            let message = e.to_string();
            if message.contains("LoadDocumentCallback") {
                "its `@context` is an address, and Teialo does not fetch what a file points to; put the context itself in the file".into()
            } else {
                message
            }
        }),
    }
}

/// What has been read, and what the person syncing should know of it.
struct Glossary<'a> {
    words: &'a Words,
    language: Option<String>,
    claims: BTreeMap<(String, String, String), Claim>,
    /// Texts left out, by language.
    languages: BTreeMap<String, usize>,
    /// Facts kept under an address, by that address.
    kept: BTreeMap<String, usize>,
    /// Terms the packs have several words for.
    unclear: BTreeMap<String, Vec<String>>,
}

impl<'a> Glossary<'a> {
    fn read(words: &'a Words, language: Option<&str>, triples: Vec<Triple>) -> std::result::Result<(Vec<Claim>, Vec<String>), String> {
        let is_type = |t: &Triple, name: &str| t.predicate.as_str() == format!("{RDF}type") && matches!(&t.object, Term::NamedNode(n) if n.as_str() == name);
        if !triples.iter().any(|t| is_type(t, &format!("{SKOS}Concept"))) {
            return Err("there is no `skos:Concept` in it, so it is not a glossary in SKOS".into());
        }
        let language = language.map(|l| Ok(Some(l.to_lowercase()))).unwrap_or_else(|| only_language(&triples))?;
        let mut out = Self { words, language, claims: BTreeMap::new(), languages: BTreeMap::new(), kept: BTreeMap::new(), unclear: BTreeMap::new() };

        // What a statement is about is said on its own too.
        let statements: HashSet<NamedOrBlankNode> = triples.iter().filter(|t| is_type(t, &format!("{RDF}Statement"))).map(|t| t.subject.clone()).collect();
        let (mut nameless, mut refused) = (0, 0);
        let mut nodes: BTreeMap<String, BTreeMap<String, Vec<Term>>> = BTreeMap::new();
        for Triple { subject, predicate, object } in triples {
            let NamedOrBlankNode::NamedNode(subject) = &subject else {
                nameless += usize::from(!statements.contains(&subject));
                continue;
            };
            if statements.contains(&subject.clone().into()) {
                continue;
            }
            if matches!(object, Term::BlankNode(_)) {
                nameless += 1;
                continue;
            }
            let (subject, predicate) = (subject.as_str(), predicate.as_str());
            if out.id(subject).is_none() || out.id(predicate).is_none() {
                refused += 1;
                continue;
            }
            // Said from either side, a link is one fact.
            let turned = match predicate.strip_prefix(SKOS) {
                Some("narrower") => Some("broader"),
                Some("hasTopConcept") => Some("topConceptOf"),
                _ => None,
            };
            let mut add = |subject: &str, predicate: &str, object: Term| {
                let values = nodes.entry(subject.to_string()).or_default().entry(predicate.to_string()).or_default();
                if !values.contains(&object) {
                    values.push(object);
                }
            };
            let (from, predicate, to) = match (turned, &object) {
                (Some(turned), Term::NamedNode(other)) if out.id(other.as_str()).is_some() => {
                    (other.as_str().to_string(), format!("{SKOS}{turned}"), oxrdf::NamedNode::new_unchecked(subject).into())
                }
                _ => (subject.to_string(), predicate.to_string(), object),
            };
            if predicate == format!("{SKOS}topConceptOf") {
                add(&from, &format!("{SKOS}inScheme"), to.clone());
            }
            add(&from, &predicate, to);
        }

        let mut unnamed = 0;
        for (subject, node) in &nodes {
            let named = out.node(subject, node);
            let is_term = node
                .get(&format!("{RDF}type"))
                .is_some_and(|types| types.iter().any(|t| matches!(t, Term::NamedNode(n) if n.as_str() == format!("{SKOS}Concept"))));
            unnamed += usize::from(is_term && !named);
        }
        let notes = out.notes(unnamed, nameless, refused);
        Ok((out.claims.into_values().collect(), notes))
    }

    /// The facts of one node. Returns whether it has a name.
    fn node(&mut self, subject: &str, node: &BTreeMap<String, Vec<Term>>) -> bool {
        let id = self.id(subject).expect("checked when it was read");
        let words = self.words;
        let skos = |name: &str| node.get(&format!("{SKOS}{name}"));
        // Where a standard name is missing, a common one stands in for it.
        let mut stands_in = BTreeSet::new();
        let mut names = self.texts(skos("prefLabel"));
        if names.is_empty() {
            for other in NAMES {
                names = self.texts(node.get(*other));
                if !names.is_empty() {
                    stands_in.insert(*other);
                    break;
                }
            }
        }
        let mut definitions = self.texts(skos("definition"));
        if definitions.is_empty() {
            definitions = self.texts(node.get(ABOUT));
            if !definitions.is_empty() {
                stands_in.insert(ABOUT);
            }
        }
        let named = !names.is_empty();
        let mut names = names.into_iter();
        if let Some(name) = names.next() {
            self.say(Claim::literal(&id, vocab::LABEL, name));
        }
        // A language has one preferred name; `en-GB` can have another than `en`.
        for alias in names.chain(self.texts(skos("altLabel"))) {
            self.say(Claim::literal(&id, vocab::ALIAS, alias));
        }
        for hidden in self.texts(skos("hiddenLabel")) {
            self.say(Claim::literal(&id, vocab::HIDDEN_ALIAS, hidden));
        }
        // Teialo has one definition from each source. SKOS allows more: the
        // others are kept as what they are.
        for (i, text) in definitions.into_iter().enumerate() {
            let predicate = if i == 0 { vocab::DEFINITION.to_string() } else { self.keep(&format!("{SKOS}definition")) };
            self.say(Claim::literal(&id, predicate, text));
        }

        for (predicate, values) in node {
            // Said above, in the language read.
            let said = stands_in.contains(predicate.as_str())
                || predicate.strip_prefix(SKOS).is_some_and(|name| ["prefLabel", "altLabel", "hiddenLabel", "definition"].contains(&name));
            for value in values {
                match value {
                    Term::NamedNode(target) if *predicate == format!("{RDF}type") => {
                        let kind = self.word(target.as_str(), &words.types);
                        self.say(Claim::relation(&id, vocab::TYPE, kind));
                    }
                    Term::NamedNode(target) => {
                        let object = self.id(target.as_str()).map_or_else(|| Object::Literal(target.as_str().into()), Object::Entity);
                        let word = self.predicate(predicate, if object.entity().is_some() { &words.links } else { &words.texts });
                        self.say(Claim::new(&id, word, object));
                    }
                    Term::Literal(literal) if !said && self.reads(literal) => {
                        let word = self.predicate(predicate, &words.texts);
                        self.say(Claim::literal(&id, word, plain(literal)));
                    }
                    Term::Literal(literal) if !self.reads(literal) => {
                        *self.languages.entry(literal.language().unwrap_or_default().to_lowercase()).or_default() += 1;
                    }
                    _ => {}
                }
            }
        }
        named
    }

    fn say(&mut self, claim: Claim) {
        self.claims.insert((claim.subject.clone(), claim.predicate.clone(), claim.object.entity().map_or_else(|| claim.id(), str::to_string)), claim);
    }

    /// The id of what `iri` names. `None` for what cannot be one: an address
    /// that means something else in Teialo, or that is not a web address or URN.
    fn id(&self, iri: &str) -> Option<String> {
        match export::id_under(&self.words.base, iri) {
            Some(own) => Some(own).filter(|id| !id.starts_with("onto:")),
            None => (export::is_address(iri) && !iri.starts_with(NS)).then(|| iri.to_string()),
        }
    }

    /// The team's word for a type or predicate, or else its address.
    fn word(&mut self, iri: &str, words: &BTreeMap<String, Vec<String>>) -> String {
        match words.get(iri).map(Vec::as_slice) {
            Some([one]) => return one.clone(),
            Some(several) => _ = self.unclear.insert(iri.to_string(), several.to_vec()),
            None => {}
        }
        match self.id(iri) {
            Some(own) if own != iri => own,
            _ if self.unclear.contains_key(iri) => iri.to_string(),
            _ => {
                *self.kept.entry(short(iri)).or_default() += 1;
                iri.to_string()
            }
        }
    }

    fn predicate(&mut self, iri: &str, words: &BTreeMap<String, Vec<String>>) -> String {
        let word = self.word(iri, words);
        if word == iri {
            self.many(iri);
        }
        word
    }

    fn keep(&mut self, iri: &str) -> String {
        *self.kept.entry(short(iri)).or_default() += 1;
        self.many(iri);
        iri.to_string()
    }

    /// A property can have any number of values unless its vocabulary says
    /// otherwise, and no pack says it of one kept under its address.
    fn many(&mut self, iri: &str) {
        self.say(Claim::relation(iri, vocab::TYPE, vocab::PREDICATE_TYPE));
        self.say(Claim::literal(iri, vocab::CARDINALITY, "many"));
    }

    fn reads(&self, literal: &Literal) -> bool {
        self.rank(literal).is_some()
    }

    /// How well a text's language fits: exactly, untagged, or a variety of it.
    fn rank(&self, literal: &Literal) -> Option<usize> {
        let (Some(tag), Some(wanted)) = (literal.language().map(str::to_lowercase), &self.language) else { return Some(1) };
        match tag.strip_prefix(wanted.as_str()) {
            Some("") => Some(0),
            Some(rest) if rest.starts_with('-') => Some(2),
            _ => None,
        }
    }

    /// The texts among `values` in the language read, best first.
    fn texts(&self, values: Option<&Vec<Term>>) -> Vec<String> {
        let mut texts: Vec<(usize, &str)> = values
            .into_iter()
            .flatten()
            .filter_map(|v| if let Term::Literal(l) = v { Some((self.rank(l)?, l.value())) } else { None })
            .filter(|(_, text)| !text.trim().is_empty())
            .collect();
        texts.sort();
        texts.into_iter().map(|(_, text)| text.to_string()).collect()
    }

    fn notes(&self, unnamed: usize, nameless: usize, refused: usize) -> Vec<String> {
        let mut notes = Vec::new();
        let counted = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        let list = |counts: &BTreeMap<String, usize>| counts.iter().map(|(name, n)| format!("{name} {n}")).collect::<Vec<_>>().join(", ");
        let language = self.language.as_deref().unwrap_or_default();
        if !self.languages.is_empty() {
            let total = self.languages.values().sum();
            notes.push(format!(
                "left out {} in other languages ({}): this source reads `{language}`, set with `language`.",
                counted(total, "text"),
                list(&self.languages)
            ));
        }
        if unnamed > 0 {
            let which = if language.is_empty() { String::new() } else { format!(" in `{language}`") };
            notes.push(format!("{} no name{which}.", if unnamed == 1 { "1 term has".into() } else { format!("{unnamed} terms have") }));
        }
        if nameless > 0 {
            notes.push(format!("left out {} about things the file gives no address (blank nodes).", counted(nameless, "fact")));
        }
        if refused > 0 {
            notes.push(format!("left out {} whose address is not a web address or a URN, or is one of Teialo's own.", counted(refused, "fact")));
        }
        for (iri, words) in &self.unclear {
            let words: Vec<String> = words.iter().map(|w| format!("`{w}`")).collect();
            notes.push(format!("your packs have {} for `{}`, so it keeps its address: choose one with `map`.", words.join(" and "), short(iri)));
        }
        if !self.kept.is_empty() {
            notes.push(format!("kept under their own address, as your packs have no word for them: {}.", list(&self.kept)));
        }
        notes
    }
}

/// The language to read when none is set: the only one there is, or English.
fn only_language(triples: &[Triple]) -> std::result::Result<Option<String>, String> {
    let tag = |t: &Triple| if let Term::Literal(l) = &t.object { l.language().map(|tag| tag.split('-').next().unwrap_or(tag).to_lowercase()) } else { None };
    let found: BTreeSet<String> = triples.iter().filter_map(tag).collect();
    if found.len() <= 1 || found.contains("en") {
        return Ok(if found.len() == 1 { found.into_iter().next() } else { found.get("en").cloned() });
    }
    Err(format!("it is in several languages ({}): say which to read with `language`", found.into_iter().collect::<Vec<_>>().join(", ")))
}

/// A literal as JSON: numbers and booleans as such, and anything else as text.
fn plain(literal: &Literal) -> Value {
    let text = literal.value();
    let datatype = literal.datatype();
    let read = match datatype.as_str().strip_prefix(XSD) {
        Some("boolean") => matches!(text, "true" | "1").then_some(true).or_else(|| matches!(text, "false" | "0").then_some(false)).map(Value::from),
        Some("integer") => text.parse::<i64>().map(Value::from).ok().or_else(|| text.parse::<u64>().map(Value::from).ok()),
        Some("double") => text.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number),
        _ if datatype.as_str() == format!("{RDF}JSON") => serde_json::from_str(text).ok(),
        _ => None,
    };
    read.unwrap_or_else(|| text.into())
}
