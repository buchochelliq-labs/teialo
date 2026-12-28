//! Data catalogs in [DCAT 3](https://www.w3.org/TR/vocab-dcat-3/), the W3C
//! standard that data portals and catalog tools exchange.
//!
//! - `kind = "dcat"` reads catalogs from a file (the `dcat` feature).
//! - [`Graph::export_dcat`](crate::graph::Graph::export_dcat) writes the team's
//!   own, with each catalog it read as a catalog of its own inside.
//!
//! The packs say what a catalog, a dataset or a theme is called, as for
//! [`crate::skos`]. DCAT describes datasets, not their columns or keys: the
//! report counts what stays behind. `docs/VOCABULARY.md` specifies both ways.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::export::{by_word, count};
pub use crate::rdf::LeftOut;

/// What a DCAT export holds, and what DCAT has no way to say.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DcatReport {
    pub catalogs: usize,
    /// Series of datasets too, as DCAT has them.
    pub datasets: usize,
    pub services: usize,
    /// Facts written, in any words.
    pub facts: usize,
    /// Facts written in the team's own words, which other tools may pass over,
    /// by predicate.
    pub own_words: BTreeMap<String, usize>,
    /// Links left out because they lead to what DCAT does not describe, such
    /// as a column, by predicate.
    pub not_described: BTreeMap<String, usize>,
    /// Terms left out because no dataset has them as a theme or names them.
    pub other_terms: usize,
    /// Disagreements: DCAT can give one side only, or neither.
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

impl DcatReport {
    /// What DCAT had no way to say, a sentence each.
    pub fn losses(&self) -> Vec<String> {
        let mut out = crate::export::Lost {
            standard: "DCAT",
            conflicts: &self.conflicts,
            own_words: &self.own_words,
            plainer: self.plainer,
            not_now: self.not_now,
            proposals: self.proposals,
        }
        .sentences();
        if !self.not_described.is_empty() {
            out.push(format!(
                "left out links to what is not in the file, such as columns: {}. DCAT describes datasets, not what is inside them.",
                by_word(&self.not_described)
            ));
        }
        if self.other_terms > 0 {
            out.push(format!("left out {} that no dataset uses: `--format skos` writes your whole glossary.", count(self.other_terms, "term")));
        }
        out
    }
}
