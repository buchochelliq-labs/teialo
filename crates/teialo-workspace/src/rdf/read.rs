//! `kind = "skos"` and `kind = "dcat"`: a glossary or a data catalog read from
//! a file, in Turtle or JSON-LD.
//!
//! A thing keeps its address as its id, so a term of another glossary is never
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

use super::{ABOUT, DCAT, DISTRIBUTION, FOAF_NAME, IN_CATALOG, Nested, RDF, SKOS, TITLE, VCARD_NAME, Words, XSD, choose, is_iri, nested, short};
use crate::export::{self, Mappings, NS};
use crate::kinds::{ConfiguredSource, SourceContext, SourceKind, settings};
use crate::workspace::Result;

/// What a thing is called, best first, where it has no `skos:prefLabel`.
const NAMES: &[&str] = &["http://www.w3.org/2000/01/rdf-schema#label", TITLE, "http://purl.org/dc/elements/1.1/title", FOAF_NAME, VCARD_NAME];
const PART_OF: &str = "http://purl.org/dc/terms/isPartOf";

/// What a file must have to be of a kind, and what to call it. The kinds are
/// read alike: a catalog's file can have the terms it uses, too.
pub(crate) struct Standard {
    name: &'static str,
    title: &'static str,
    /// One of these types.
    needs: &'static [&'static str],
    refusal: &'static str,
    /// One of those things.
    one: &'static str,
}

#[cfg(feature = "skos")]
pub(crate) const SKOS_FILE: Standard = Standard {
    name: "skos",
    title: "SKOS",
    needs: &["http://www.w3.org/2004/02/skos/core#Concept"],
    refusal: "there is no `skos:Concept` in it, so it is not a glossary in SKOS",
    one: "term",
};

#[cfg(feature = "dcat")]
pub(crate) const DCAT_FILE: Standard = Standard {
    name: "dcat",
    title: "DCAT",
    needs: &[
        "http://www.w3.org/ns/dcat#Dataset",
        "http://www.w3.org/ns/dcat#Catalog",
        "http://www.w3.org/ns/dcat#DatasetSeries",
        "http://www.w3.org/ns/dcat#DataService",
    ],
    refusal: "there is no `dcat:Dataset` or `dcat:Catalog` in it, so it is not a data catalog in DCAT",
    one: "catalog entry",
};

pub(crate) struct RdfKind(pub &'static Standard);

impl SourceKind for RdfKind {
    fn name(&self) -> &str {
        self.0.name
    }

    fn configure(&self, table: &toml::Table) -> std::result::Result<Box<dyn ConfiguredSource>, String> {
        let config: RdfFile = settings(table)?;
        config.format(self.0)?;
        for (term, id) in &config.map {
            export::check_term(term).map_err(|_| format!("`map` names `{term}`, which is neither a term such as `skos:broader` nor an https:// address"))?;
            if id.starts_with("onto:") || id.trim().is_empty() {
                return Err(format!("`map` gives `{term}` the name `{id}`; use a type or predicate of your packs"));
            }
        }
        Ok(Box::new(Configured { standard: self.0, file: config }))
    }
}

struct Configured {
    standard: &'static Standard,
    file: RdfFile,
}

/// A file, relative to the workspace root.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RdfFile {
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

impl RdfFile {
    fn format(&self, standard: &Standard) -> std::result::Result<Format, String> {
        match self.path.rsplit_once('.').map(|(_, ending)| ending.to_ascii_lowercase()).as_deref() {
            Some("ttl" | "nt") => Ok(Format::Turtle),
            Some("jsonld" | "json") => Ok(Format::JsonLd),
            _ => Err(format!(
                "`{}` is not a file Teialo can read {} from: it must end in .ttl or .nt (Turtle), or .jsonld or .json (JSON-LD)",
                self.path, standard.title
            )),
        }
    }
}

impl ConfiguredSource for Configured {
    fn open(&self, cx: &SourceContext) -> Result<Box<dyn Source>> {
        let mappings = Mappings::load(cx.workspace, cx.store)?;
        let mut words = Words::new(export::base(cx.workspace, &Default::default())?, &mappings);
        for (term, id) in &self.file.map {
            for of in [&mut words.types, &mut words.texts, &mut words.links] {
                of.insert(export::expand(term), vec![id.clone()]);
            }
        }
        let file = cx.resolve_path(&self.file.path);
        Ok(Box::new(RdfSource { info: cx.info.clone(), file, standard: self.standard, config: self.file.clone(), words }))
    }

    fn own_access(&self) -> bool {
        false
    }

    fn after_vocabulary(&self) -> bool {
        true
    }
}

struct RdfSource {
    info: SourceInfo,
    file: std::path::PathBuf,
    standard: &'static Standard,
    config: RdfFile,
    words: Words,
}

impl Source for RdfSource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    fn fetch(&self, _cursor: Option<&str>) -> std::result::Result<Page, SourceError> {
        let source_id = || self.info.id.clone();
        let path = &self.config.path;
        let bytes = std::fs::read(&self.file).map_err(|e| SourceError::Unavailable { source_id: source_id(), message: format!("{path}: {e}") })?;
        let (claims, notes) = self
            .config
            .format(self.standard)
            .and_then(|format| parse(&bytes, format))
            .and_then(|triples| Reading::read(self.standard, &self.words, self.config.language.as_deref(), triples))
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

/// The properties of one thing in the file.
type Node = BTreeMap<String, Vec<Term>>;

fn is_a(node: &Node, class: &str) -> bool {
    node.get(&format!("{RDF}type")).is_some_and(|types| types.iter().any(|t| matches!(t, Term::NamedNode(n) if n.as_str() == class)))
}

/// Said from either side, a link is one fact: the property it is kept as.
fn turned(predicate: &str) -> Option<String> {
    let of = |space: &str, name: &str| Some(format!("{space}{name}"));
    match short(predicate).as_str() {
        "skos:narrower" => of(SKOS, "broader"),
        "skos:hasTopConcept" => of(SKOS, "topConceptOf"),
        "dcat:dataset" | "dcat:catalog" | "dcat:service" | "dcat:resource" => Some(IN_CATALOG.into()),
        "dcat:isDistributionOf" => Some(DISTRIBUTION.into()),
        "dcat:seriesMember" => of(DCAT, "inSeries"),
        "dcterms:hasPart" => Some(PART_OF.into()),
        _ => None,
    }
}

/// What has been read, and what the person syncing should know of it.
struct Reading<'a> {
    words: &'a Words,
    language: Option<String>,
    claims: BTreeMap<(String, String, String), Claim>,
    /// Things the file gives no address, by the name it uses for them.
    nameless: BTreeMap<String, Node>,
    /// The types of the things in the file, in the team's words.
    kinds: BTreeMap<String, BTreeSet<String>>,
    /// Texts left out, by language.
    languages: BTreeMap<String, usize>,
    /// Things left out for want of an address, by what leads to them.
    lost: BTreeMap<String, usize>,
    /// Facts kept under an address, by that address.
    kept: BTreeMap<String, usize>,
    /// Terms the packs have several words for.
    unclear: BTreeMap<String, Vec<String>>,
}

impl<'a> Reading<'a> {
    fn read(format: &Standard, words: &'a Words, language: Option<&str>, triples: Vec<Triple>) -> std::result::Result<(Vec<Claim>, Vec<String>), String> {
        let is_type = |t: &Triple, name: &str| t.predicate.as_str() == format!("{RDF}type") && matches!(&t.object, Term::NamedNode(n) if n.as_str() == name);
        if !triples.iter().any(|t| format.needs.iter().any(|class| is_type(t, class))) {
            return Err(format.refusal.into());
        }
        let language = language.map(|l| Ok(Some(l.to_lowercase()))).unwrap_or_else(|| only_language(&triples))?;
        let mut out = Self {
            words,
            language,
            claims: BTreeMap::new(),
            nameless: BTreeMap::new(),
            kinds: BTreeMap::new(),
            languages: BTreeMap::new(),
            lost: BTreeMap::new(),
            kept: BTreeMap::new(),
            unclear: BTreeMap::new(),
        };

        // What a statement is about is said on its own too, and an export of
        // this workspace says again who said what.
        let statements: HashSet<NamedOrBlankNode> = triples.iter().filter(|t| is_type(t, &format!("{RDF}Statement"))).map(|t| t.subject.clone()).collect();
        let added = [format!("{}export/", words.base), format!("{}source/", words.base)];
        let is_added = |iri: &str| added.iter().any(|path| iri.starts_with(path));
        let mut refused = 0;
        let mut nodes: BTreeMap<String, Node> = BTreeMap::new();
        let mut also_added: BTreeSet<String> = BTreeSet::new();
        for Triple { subject, predicate, object } in triples {
            if let (NamedOrBlankNode::NamedNode(n), Term::BlankNode(inner)) = (&subject, &object)
                && is_added(n.as_str())
            {
                also_added.insert(inner.as_str().into());
            }
            if statements.contains(&subject)
                || matches!(&subject, NamedOrBlankNode::NamedNode(n) if is_added(n.as_str()))
                || matches!(&object, Term::NamedNode(n) if is_added(n.as_str()))
            {
                continue;
            }
            let mut predicate = predicate.as_str().to_string();
            let named = matches!(subject, NamedOrBlankNode::NamedNode(_));
            let usable = |node: &Self, name: &NamedOrBlankNode| if let NamedOrBlankNode::NamedNode(n) = name { node.id(n.as_str()).is_some() } else { true };
            if !usable(&out, &subject) || out.id(&predicate).is_none() {
                refused += 1;
                continue;
            }
            let (mut from, mut to) = (subject, object);
            if let Some(turned) = turned(&predicate) {
                let other = match &to {
                    Term::NamedNode(n) => Some(NamedOrBlankNode::from(n.clone())),
                    Term::BlankNode(n) => Some(n.clone().into()),
                    _ => None,
                };
                if let Some(other) = other.filter(|other| usable(&out, other) && (named || turned == DISTRIBUTION)) {
                    to = std::mem::replace(&mut from, other).into();
                    predicate = turned;
                }
            }
            let node = match &from {
                NamedOrBlankNode::NamedNode(n) => nodes.entry(n.as_str().to_string()).or_default(),
                NamedOrBlankNode::BlankNode(n) => out.nameless.entry(n.as_str().to_string()).or_default(),
            };
            let mut add = |predicate: &str, object: &Term| {
                let values = node.entry(predicate.to_string()).or_default();
                if !values.contains(object) {
                    values.push(object.clone());
                }
            };
            if predicate == format!("{SKOS}topConceptOf") {
                add(&format!("{SKOS}inScheme"), &to);
            }
            add(&predicate, &to);
        }

        out.nameless.retain(|name, _| !also_added.contains(name));

        for (subject, node) in &nodes {
            let types = node.get(&format!("{RDF}type")).into_iter().flatten();
            let types = types.filter_map(|t| if let Term::NamedNode(n) = t { Some(out.kind(node, n.as_str())) } else { None }).collect();
            out.kinds.insert(subject.clone(), types);
        }
        // An address is kept with the dataset, so its distribution needs no
        // entry of its own.
        let with_address = |iri: &str| nodes.get(iri).is_some_and(|node| out.value(nested(DISTRIBUTION).expect("it is listed"), node).is_some());
        let folded: BTreeSet<String> = nodes
            .values()
            .filter_map(|node| node.get(DISTRIBUTION))
            .flatten()
            .filter_map(|t| if let Term::NamedNode(n) = t { Some(n.as_str()) } else { None })
            .filter(|iri| with_address(iri))
            .map(str::to_string)
            .collect();
        out.count_unlinked(&nodes);
        let mut unnamed = 0;
        for (subject, node) in nodes.iter().filter(|(subject, _)| !folded.contains(*subject)) {
            let named = out.node(subject, node, &nodes);
            unnamed += usize::from(!named && format.needs.iter().any(|class| is_a(node, class)));
        }
        let notes = out.notes(format, unnamed, refused);
        Ok((out.claims.into_values().collect(), notes))
    }

    /// Things without an address that nothing in the file leads to.
    fn count_unlinked(&mut self, nodes: &BTreeMap<String, Node>) {
        let linked: BTreeSet<&str> = nodes
            .values()
            .chain(self.nameless.values())
            .flat_map(|node| node.values().flatten())
            .filter_map(|t| if let Term::BlankNode(n) = t { Some(n.as_str()) } else { None })
            .collect();
        let unlinked = self.nameless.keys().filter(|name| !linked.contains(name.as_str())).count();
        if unlinked > 0 {
            self.lost.insert("that nothing leads to".into(), unlinked);
        }
    }

    /// The facts of one node. Returns whether it has a name.
    fn node(&mut self, subject: &str, node: &Node, nodes: &BTreeMap<String, Node>) -> bool {
        let id = self.id(subject).expect("checked when it was read");
        let words = self.words;
        let skos = |name: &str| node.get(&format!("{SKOS}{name}"));
        // Where a standard name is missing, a common one stands in for it.
        let mut stands_in = BTreeSet::new();
        let mut names = self.texts(skos("prefLabel"));
        if names.is_empty() {
            let in_dcat =
                node.get(&format!("{RDF}type")).is_some_and(|types| types.iter().any(|t| matches!(t, Term::NamedNode(n) if n.as_str().starts_with(DCAT))));
            // DCAT names its things with one of these, and not with the others.
            for other in in_dcat.then_some(&TITLE).into_iter().chain(NAMES) {
                names = self.texts(node.get(*other));
                if !names.is_empty() {
                    stands_in.insert(*other);
                    break;
                }
            }
        }
        let mut definitions = self.texts(skos("definition"));
        let mut described = format!("{SKOS}definition");
        if definitions.is_empty() {
            definitions = self.texts(node.get(ABOUT));
            if !definitions.is_empty() {
                stands_in.insert(ABOUT);
                described = ABOUT.into();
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
        // Teialo has one definition from each source. A file can have more: the
        // others are kept as what they are.
        for (i, text) in definitions.into_iter().enumerate() {
            let predicate = if i == 0 { vocab::DEFINITION.to_string() } else { self.keep(&described) };
            self.say(Claim::literal(&id, predicate, text));
        }

        for (predicate, values) in node {
            // Said above, in the language read.
            let said = stands_in.contains(predicate.as_str())
                || predicate.strip_prefix(SKOS).is_some_and(|name| ["prefLabel", "altLabel", "hiddenLabel", "definition"].contains(&name));
            for value in values {
                if let Some(nested) = nested(predicate)
                    && self.nested(&id, nested, predicate, value, nodes)
                {
                    continue;
                }
                match value {
                    Term::NamedNode(target) if *predicate == format!("{RDF}type") => {
                        let own = words.types.get(target.as_str()).is_some_and(|several| several.iter().any(|word| self.says(node, predicate, word)));
                        if !own {
                            let kind = self.word(target.as_str(), &words.types);
                            self.say(Claim::relation(&id, vocab::TYPE, kind));
                        }
                    }
                    Term::NamedNode(target) => {
                        let object = self.id(target.as_str()).map_or_else(|| Object::Literal(target.as_str().into()), Object::Entity);
                        let word = self.predicate(predicate, if object.entity().is_some() { &words.links } else { &words.texts }, target.as_str());
                        self.say(Claim::new(&id, word, object));
                    }
                    Term::BlankNode(_) => *self.lost.entry(short(predicate)).or_default() += 1,
                    Term::Literal(literal) if !said && self.reads(literal) => {
                        let word = self.predicate(predicate, &words.texts, "");
                        self.say(Claim::literal(&id, word, plain(literal)));
                    }
                    Term::Literal(literal) => self.pass_over(literal),
                }
            }
        }
        named
    }

    /// What is on a thing of its own in the standard and one text in Teialo.
    /// Returns whether it was.
    fn nested(&mut self, id: &str, nested: &Nested, predicate: &str, value: &Term, nodes: &BTreeMap<String, Node>) -> bool {
        // A person or team with an address is one to link to. A distribution is not:
        // its dataset is what people look for.
        let (inner, address) = match value {
            Term::BlankNode(n) => (self.nameless.get(n.as_str()), None),
            Term::NamedNode(n) if nested.address => (nodes.get(n.as_str()), self.id(n.as_str())),
            _ => return false,
        };
        let Some(inner) = inner.cloned() else { return false };
        let Some((found, texts)) = self.value(nested, &inner) else { return false };
        let mut qualifiers: BTreeMap<String, Value> = BTreeMap::new();
        qualifiers.extend(address.map(|id| ("id".to_string(), Value::from(id))));
        for (property, values) in &inner {
            let key = if *property == format!("{RDF}type") { "type".to_string() } else { short(property) };
            // Said by the fact itself, unless where it stood says more: a
            // `dcat:downloadURL` is a file, and any address is not a mere name.
            let said = |value: &Term| {
                key == found
                    && match value {
                        Term::NamedNode(n) => found == nested.values[0] && texts.iter().any(|t| t == n.as_str()),
                        Term::Literal(l) => (found == nested.values[0] || !nested.address) && texts.iter().any(|t| t == l.value()),
                        Term::BlankNode(_) => false,
                    }
            };
            let mut kept: Vec<Value> = Vec::new();
            for value in values {
                match value {
                    _ if said(value) => {}
                    Term::NamedNode(n) if key == "type" => kept.push(short(n.as_str()).into()),
                    Term::NamedNode(n) => kept.push(n.as_str().into()),
                    Term::Literal(literal) if self.reads(literal) => kept.push(plain(literal)),
                    Term::Literal(literal) => self.pass_over(literal),
                    Term::BlankNode(_) => *self.lost.entry(key.clone()).or_default() += 1,
                }
            }
            if key == "type" && kept == [Value::from(nested.class)] {
                continue;
            }
            match kept.len() {
                0 => {}
                1 => _ = qualifiers.insert(key, kept.remove(0)),
                _ => _ = qualifiers.insert(key, kept.into()),
            }
        }
        let word = self.words.texts.get(predicate).map_or(&self.words.links, |_| &self.words.texts);
        let word = self.predicate(predicate, word, "");
        for text in texts {
            self.say(Claim { qualifiers: qualifiers.clone(), ..Claim::literal(id, &word, text) });
        }
        true
    }

    /// Which property of a nested thing has its text, and the text.
    fn value(&self, nested: &Nested, inner: &Node) -> Option<(&'static str, Vec<String>)> {
        nested.values.iter().find_map(|property| {
            let values = inner.get(&export::expand(property));
            let address = |iri: &str| if nested.address { iri.to_string() } else { iri.trim_start_matches("mailto:").to_string() };
            let mut texts: Vec<String> =
                values.into_iter().flatten().filter_map(|t| if let Term::NamedNode(n) = t { Some(address(n.as_str())) } else { None }).collect();
            texts.extend(self.texts(values).into_iter().filter(|text| !nested.address || is_iri(text)));
            // Someone has one name; data can be in several places.
            texts.truncate(if nested.address { usize::MAX } else { 1 });
            (!texts.is_empty()).then_some((*property, texts))
        })
    }

    fn pass_over(&mut self, literal: &Literal) {
        if !self.reads(literal) {
            *self.languages.entry(literal.language().unwrap_or_default().to_lowercase()).or_default() += 1;
        }
    }

    /// Whether `node` says of `predicate` what is the team's own `word`, beside
    /// the standard's term for it.
    fn says(&self, node: &Node, predicate: &str, word: &str) -> bool {
        let own = export::iri(&self.words.base, word);
        node.get(predicate).is_some_and(|values| values.iter().any(|t| matches!(t, Term::NamedNode(n) if n.as_str() == own)))
    }

    /// What `iri` is as the type of `node`, if the packs have a word for it.
    fn kind(&self, node: &Node, iri: &str) -> String {
        let several = self.words.types.get(iri).into_iter().flatten();
        let own = several.into_iter().find(|word| self.says(node, &format!("{RDF}type"), word)).map(String::as_str);
        own.or_else(|| choose(&self.words.types, iri)).map(str::to_string).or_else(|| self.id(iri)).unwrap_or_default()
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
        if let Some(word) = choose(words, iri) {
            return word.to_string();
        }
        if let Some(several) = words.get(iri) {
            self.unclear.insert(iri.to_string(), several.to_vec());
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

    /// The word for the property `iri` that leads to `target`, if it leads to one.
    fn predicate(&mut self, iri: &str, words: &BTreeMap<String, Vec<String>>, target: &str) -> String {
        // A pack's word can be narrower than the standard's: `in_dataset` is only
        // one way to be `dcterms:isPartOf`. It is not used for another type of thing.
        let range = choose(words, iri).and_then(|word| self.words.ranges.get(word));
        let is_pack = |kind: &String| self.words.types.values().flatten().any(|word| word == kind);
        let other = |kinds: &&BTreeSet<String>| !kinds.is_empty() && kinds.iter().all(|kind| is_pack(kind) && Some(kind) != range);
        if range.is_some() && self.kinds.get(target).filter(other).is_some() {
            return self.keep(iri);
        }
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

    fn notes(&self, format: &Standard, unnamed: usize, refused: usize) -> Vec<String> {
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
            notes.push(format!("{} no name{which}.", if unnamed == 1 { format!("1 {} has", format.one) } else { format!("{unnamed} {}s have", format.one) }));
        }
        if !self.lost.is_empty() {
            notes.push(format!("left out things the file gives no address of their own (blank nodes): {}.", list(&self.lost)));
        }
        if refused > 0 {
            notes.push(format!("left out {} whose address is not a web address or a URN, or is one of Teialo's own.", counted(refused, "fact")));
        }
        for (iri, words) in &self.unclear {
            let words: Vec<String> = words.iter().map(|w| format!("`{w}`")).collect();
            notes.push(format!("your packs have {} for `{}`, so it keeps its address: choose one with `map`.", words.join(" and "), short(iri)));
        }
        if !self.kept.is_empty() {
            notes.push(format!("kept under their own address, as your packs have no word that fits: {}.", list(&self.kept)));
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
        // Whole numbers: `nonNegativeInteger`, `long` and the like are kinds of it.
        Some("integer" | "nonNegativeInteger" | "positiveInteger" | "long" | "int" | "short" | "unsignedLong" | "unsignedInt") => {
            text.parse::<i64>().map(Value::from).ok().or_else(|| text.parse::<u64>().map(Value::from).ok())
        }
        Some("double") => text.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number),
        _ if datatype.as_str() == format!("{RDF}JSON") => serde_json::from_str(text).ok(),
        _ => None,
    };
    read.unwrap_or_else(|| text.into())
}
