//! What [`crate::skos`] and [`crate::dcat`] share: reading and writing RDF in
//! the words the packs map to a standard, with nothing left out unsaid.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::export::{self, Mappings, STANDARDS};

#[cfg(feature = "rdf")]
pub(crate) mod read;
pub(crate) mod write;

pub(crate) const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
pub(crate) const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
pub(crate) const SKOS: &str = "http://www.w3.org/2004/02/skos/core#";
pub(crate) const DCAT: &str = "http://www.w3.org/ns/dcat#";
const TITLE: &str = "http://purl.org/dc/terms/title";
const ABOUT: &str = "http://purl.org/dc/terms/description";
const FOAF_NAME: &str = "http://xmlns.com/foaf/0.1/name";
const VCARD_NAME: &str = "http://www.w3.org/2006/vcard/ns#fn";
#[cfg(feature = "rdf")]
const DISTRIBUTION: &str = "http://www.w3.org/ns/dcat#distribution";
const IN_CATALOG: &str = "http://www.w3.org/ns/dcat#inCatalog";

/// A disagreement in an export.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LeftOut {
    pub id: String,
    pub predicate: String,
    /// The value written, if any.
    pub written: Option<String>,
    pub left_out: Vec<String>,
}

/// A property that leads to a thing of its own where Teialo has the one text
/// that matters: `available_at` is the address on a `dcat:Distribution`.
pub(crate) struct Nested {
    /// All of these are terms with a prefix.
    pub property: &'static str,
    pub class: &'static str,
    /// Where the text is, best first. It is written as the first.
    pub values: &'static [&'static str],
    /// Whether the text is an address.
    pub address: bool,
}

const fn person(property: &'static str) -> Nested {
    Nested { property, class: "foaf:Agent", values: &["foaf:name", "rdfs:label", "skos:prefLabel", "dcterms:title"], address: false }
}

const NESTED: &[Nested] = &[
    Nested { property: "dcat:distribution", class: "dcat:Distribution", values: &["dcat:accessURL", "dcat:downloadURL"], address: true },
    person("dcterms:publisher"),
    person("dcterms:creator"),
    person("dcterms:contributor"),
    Nested { property: "dcat:contactPoint", class: "vcard:Kind", values: &["vcard:fn", "vcard:hasEmail"], address: false },
];

/// `iri` is a whole address.
pub(crate) fn nested(iri: &str) -> Option<&'static Nested> {
    let short = short(iri);
    NESTED.iter().find(|n| n.property == short)
}

/// Whether `text` can stand as an address in a file: `s3://bucket/key` too,
/// which is no id in Teialo.
pub(crate) fn is_iri(text: &str) -> bool {
    text.split_once(':').is_some_and(|(scheme, rest)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
            && !rest.is_empty()
            && export::is_path(rest)
    })
}

/// `skos:broader` for its address, if it is a standard's.
pub(crate) fn short(iri: &str) -> String {
    let standard = STANDARDS.iter().find_map(|(prefix, ns)| Some((prefix, iri.strip_prefix(ns)?)));
    standard.map_or_else(|| iri.to_string(), |(prefix, name)| format!("{prefix}:{name}"))
}

/// The team's words for the terms of standards, by address.
#[derive(Default)]
pub(crate) struct Words {
    pub base: String,
    pub types: BTreeMap<String, Vec<String>>,
    pub links: BTreeMap<String, Vec<String>>,
    pub texts: BTreeMap<String, Vec<String>>,
    /// Predicate → the type of what it leads to.
    #[cfg(feature = "rdf")]
    pub ranges: BTreeMap<String, String>,
}

impl Words {
    pub fn new(base: String, mappings: &Mappings) -> Self {
        let mut words = Self {
            base,
            #[cfg(feature = "rdf")]
            ranges: mappings.ranges.clone(),
            ..Self::default()
        };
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
        words
    }
}

/// The word to read `iri` as: the only one, or of several the one that has the
/// standard's own name, as `Dataset` has for `dcat:Dataset`.
pub(crate) fn choose<'a>(words: &'a BTreeMap<String, Vec<String>>, iri: &str) -> Option<&'a str> {
    let plain = |name: &str| name.replace(['_', '-'], "").to_lowercase();
    let own = plain(iri.rsplit(['#', '/']).next().unwrap_or(iri));
    match words.get(iri)?.as_slice() {
        [one] => Some(one),
        several => several.iter().find(|word| plain(word) == own).map(String::as_str),
    }
}
