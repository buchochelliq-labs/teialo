//! Business glossaries in [SKOS](https://www.w3.org/TR/skos-reference/), the
//! W3C standard that glossary and catalog tools exchange.
//!
//! - `kind = "skos"` reads a glossary from a file (the `skos` feature).
//! - [`Graph::export_skos`](crate::graph::Graph::export_skos) writes the
//!   team's own.
//!
//! What a term, a broader term or a glossary is called is for the packs to say,
//! with [`vocab::MAPS_TO`](teialo_core::vocab::MAPS_TO): both directions go by it.
//! What a pack has no word for keeps its address, so it can go out as it came in.
//! `docs/VOCABULARY.md` specifies both.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::export::STANDARDS;

#[cfg(feature = "skos")]
pub(crate) mod read;
pub(crate) mod write;

const SKOS: &str = "http://www.w3.org/2004/02/skos/core#";

/// What a SKOS export holds, and what SKOS has no way to say.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SkosReport {
    pub terms: usize,
    pub glossaries: usize,
    /// Facts written, in any words.
    pub facts: usize,
    /// Facts written in the team's own words, which other tools may pass over,
    /// by predicate.
    pub own_words: BTreeMap<String, usize>,
    /// Disagreements: SKOS can give one side only, or neither.
    pub conflicts: Vec<LeftOut>,
    /// Facts written without their dates or qualifiers.
    pub plainer: usize,
    /// Facts left out because they have ended or not begun.
    pub not_now: usize,
    /// Proposals left out, as nobody has accepted them.
    pub proposals: usize,
    /// Facts left out because `onto:scope` limits who may read them.
    pub withheld: usize,
}

/// A disagreement in a SKOS export.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LeftOut {
    pub id: String,
    pub predicate: String,
    /// The value written, if any.
    pub written: Option<String>,
    pub left_out: Vec<String>,
}

/// `skos:broader` for its address, if it is a standard's.
fn short(iri: &str) -> String {
    let standard = STANDARDS.iter().find_map(|(prefix, ns)| Some((prefix, iri.strip_prefix(ns)?)));
    standard.map_or_else(|| iri.to_string(), |(prefix, name)| format!("{prefix}:{name}"))
}
