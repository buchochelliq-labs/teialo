//! Links between glossaries in [SSSOM](https://mapping-commons.github.io/sssom/),
//! the standard for sharing mappings between vocabularies, version 1.0, as TSV.
//!
//! SKOS has the same kinds of link, and no place for who made one, why, or how
//! sure they were. SSSOM has.
//!
//! - `kind = "sssom"` reads a file of links.
//! - [`Graph::export_sssom`](crate::graph::Graph::export_sssom) writes the team's.
//!
//! Which relationships are links is for the packs to say (see [`crate::links`]),
//! and what each is called elsewhere too, with `maps_to`.

use std::collections::BTreeMap;

use serde::Serialize;

pub(crate) mod read;
pub(crate) mod write;

/// Prefixes that every SSSOM file has without declaring them.
const BUILT_IN: &[(&str, &str)] = &[
    ("linkml", "https://w3id.org/linkml/"),
    ("owl", "http://www.w3.org/2002/07/owl#"),
    ("rdf", "http://www.w3.org/1999/02/22-rdf-syntax-ns#"),
    ("rdfs", "http://www.w3.org/2000/01/rdf-schema#"),
    ("semapv", "https://w3id.org/semapv/vocab/"),
    ("skos", "http://www.w3.org/2004/02/skos/core#"),
    ("sssom", "https://w3id.org/sssom/"),
    ("xsd", "http://www.w3.org/2001/XMLSchema#"),
];

/// How a link read from a file keeps what is not said of a link otherwise.
const CONFIDENCE: &str = "confidence";
const JUSTIFICATION: &str = "justification";
const DATE: &str = "mapping_date";

/// A person made the link.
const BY_HAND: &str = "semapv:ManualMappingCuration";
const REVIEWED: &str = "semapv:MappingReview";
const UNSPECIFIED: &str = "semapv:UnspecifiedMatching";

/// What an SSSOM export holds, and what it leaves out.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SssomReport {
    pub links: usize,
    /// Those to or from a term that no source here describes.
    pub broken: usize,
    /// Links under a relationship that maps to no standard, by relationship.
    pub own_words: BTreeMap<String, usize>,
    /// Links written without the dates between which they hold, or without
    /// qualifiers that SSSOM has no column for.
    pub plainer: usize,
    /// Links left out because they have ended or not begun.
    pub not_now: usize,
    /// Suggestions left out, as nobody has accepted them.
    pub proposals: usize,
    /// Facts left out because `onto:scope` limits who may read them.
    pub withheld: usize,
    /// No licence is set, which the file has to say.
    pub unlicensed: bool,
}

impl SssomReport {
    /// What SSSOM had no way to say, a sentence each.
    pub fn losses(&self) -> Vec<String> {
        let links = |n| crate::export::count(n, "link");
        let mut out = Vec::new();
        if self.broken > 0 {
            out.push(format!("wrote {} to or from a term that no source here describes: broken here, and maybe not elsewhere.", links(self.broken)));
        }
        if !self.own_words.is_empty() {
            let words = crate::export::by_word(&self.own_words);
            out.push(format!("no standard has a word for {words}: written in your own, which other tools may pass over."));
        }
        if self.plainer > 0 {
            out.push(format!("wrote {} without their dates or details, which SSSOM has no place for.", links(self.plainer)));
        }
        if self.not_now > 0 {
            out.push(format!("left out {} that have ended or not begun.", links(self.not_now)));
        }
        if self.proposals > 0 {
            out.push(format!("left out {} nobody has accepted yet.", links(self.proposals)));
        }
        if self.unlicensed {
            out.push("SSSOM asks for a licence, and none is set: put the address of yours in `license` under [export] in teialo.toml.".into());
        }
        out
    }
}
