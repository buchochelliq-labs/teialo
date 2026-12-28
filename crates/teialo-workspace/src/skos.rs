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

pub use crate::rdf::LeftOut;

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

impl SkosReport {
    /// What SKOS had no way to say, a sentence each.
    pub fn losses(&self) -> Vec<String> {
        crate::export::Lost {
            standard: "SKOS",
            conflicts: &self.conflicts,
            own_words: &self.own_words,
            plainer: self.plainer,
            not_now: self.not_now,
            proposals: self.proposals,
        }
        .sentences()
    }
}
