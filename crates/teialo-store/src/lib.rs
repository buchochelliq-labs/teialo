//! Storage for synced records, behind one interface.
//!
//! [`Store`] is what the rest of Teialo needs from a backend: each source's
//! current generation, replaced atomically; the records of an entity; search
//! over entity text; and proposals. Two backends are included:
//!
//! - [`MemoryStore`]: no files and no C code, for tests and for embedding.
//! - `SqliteStore` (feature `sqlite`, on by default): one file on disk.
//!
//! Every backend passes the same checks, in `conformance` (feature
//! `conformance`). Graph walks are written once, on top of the interface; they
//! are bounded and report truncation instead of silently returning a partial
//! answer as complete.

use std::collections::{BTreeMap, HashSet, VecDeque};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use teialo_core::canonical::canonical_text;
use teialo_core::{Authority, Claim, Layer, Provenance, Record};

#[cfg(any(test, feature = "conformance"))]
pub mod conformance;
mod memory;
#[cfg(feature = "sqlite")]
mod sqlite;
mod text;

pub use memory::MemoryStore;
#[cfg(feature = "sqlite")]
pub use sqlite::SqliteStore;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The backend itself failed, e.g. SQLite could not read its file.
    #[error(transparent)]
    Backend(Box<dyn std::error::Error + Send + Sync>),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Sync state for one source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SourceState {
    pub source_id: String,
    pub kind: String,
    pub layer: Layer,
    pub version: Option<String>,
    pub synced_at: String,
    pub record_count: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SearchHit {
    pub id: String,
    pub score: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Edge {
    pub subject: String,
    pub predicate: String,
    pub object: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub qualifiers: BTreeMap<String, serde_json::Value>,
    pub sources: Vec<Provenance>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Completeness {
    /// Every edge within the requested depth was returned.
    CompleteWithinDepth,
    /// The edge budget was exhausted; more edges exist.
    Truncated,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Neighborhood {
    pub root: String,
    pub edges: Vec<Edge>,
    pub completeness: Completeness,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    Pending,
    Accepted,
    Rejected,
}

/// A stored proposal. The payload is opaque to the store.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredProposal {
    pub digest: String,
    pub status: ProposalStatus,
    pub created_at: String,
    pub payload: serde_json::Value,
}

/// A storage backend. Methods taking `&self` may be called while others read;
/// a `Store` moves between threads but is not shared by them without a lock.
pub trait Store: Send {
    /// Atomically replace one source's records with a complete new generation:
    /// after an error, the previous one is still there. A record attributed to
    /// another source or layer is refused, and so is one whose validity is
    /// not a date (see [`check_records`]), and a
    /// claim a source states twice is kept once.
    fn replace_source(&mut self, state: &SourceState, records: &[Record]) -> Result<()>;

    /// Forget a source and its records. Unknown sources are ignored.
    fn remove_source(&mut self, source_id: &str) -> Result<()>;

    /// Every source's state, by id.
    fn sources(&self) -> Result<Vec<SourceState>>;

    /// Every record whose subject is `id`, in the order they were stored: the
    /// source replaced last comes last. The same holds for the methods below.
    fn records_about(&self, id: &str) -> Result<Vec<Record>>;

    /// Records using `predicate`, e.g. to build a schema.
    fn records_with_predicate(&self, predicate: &str) -> Result<Vec<Record>>;

    /// Every record linking `node` to an entity, in either direction, whatever
    /// its authority or validity. One linking `node` to itself is given once.
    fn relationships_of(&self, node: &str) -> Result<Vec<Record>>;

    /// Every subject with at least one record, in order.
    fn subjects(&self) -> Result<Vec<String>>;

    /// Whether `id` is the subject of a record.
    fn entity_exists(&self, id: &str) -> Result<bool> {
        Ok(!self.records_about(id)?.is_empty())
    }

    /// Ranked lexical search over entity ids, labels, aliases and definitions,
    /// without pending proposals. All terms must match, each as the start of a
    /// word; if nothing does, any term may match. Columns
    /// (`<asset id>#<column>`) rank after everything else. Scores are only
    /// comparable within one answer, and may differ between backends.
    fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>>;

    /// Store a proposal; one with the same digest is kept as it is.
    fn put_proposal(&self, proposal: &StoredProposal) -> Result<()>;

    fn proposal(&self, digest: &str) -> Result<Option<StoredProposal>>;

    /// Proposals with `status`, or all of them, oldest first.
    fn proposals(&self, status: Option<ProposalStatus>) -> Result<Vec<StoredProposal>>;

    /// Fails for an unknown digest.
    fn set_proposal_status(&self, digest: &str, status: ProposalStatus) -> Result<()>;

    /// Breadth-first walk over entity-valued claims in both directions.
    /// Stops once `max_edges` distinct edges are collected and reports truncation.
    fn neighbors(&self, root: &str, depth: usize, max_edges: usize) -> Result<Neighborhood> {
        let mut edges = Edges::new();
        let mut seen: HashSet<String> = HashSet::from([root.to_string()]);
        let mut queue = VecDeque::from([(root.to_string(), 0usize)]);
        let mut completeness = Completeness::CompleteWithinDepth;

        'walk: while let Some((node, level)) = queue.pop_front() {
            if level >= depth {
                continue;
            }
            for record in self.relationships_of(&node)? {
                if record.provenance.authority == Authority::Proposed {
                    continue;
                }
                let key = edge_key(&record.claim)?;
                if !edges.contains_key(&key) && edges.len() >= max_edges {
                    completeness = Completeness::Truncated;
                    break 'walk;
                }
                let other = if key.0 == node { key.2.clone() } else { key.0.clone() };
                add_edge(&mut edges, key, record);
                if seen.insert(other.clone()) {
                    queue.push_back((other, level + 1));
                }
            }
        }
        Ok(Neighborhood { root: root.to_string(), edges: edges.into_values().collect(), completeness })
    }

    /// Every relationship of `node`, in both directions, without a limit, so a
    /// caller can filter before it counts. Edges are keyed by subject,
    /// predicate, object and qualifiers, with every source that asserted them.
    /// Includes relationships that have ended or not begun; see [`Store::edges_at`].
    fn edges_of(&self, node: &str) -> Result<Vec<Edge>> {
        collect_edges(self.relationships_of(node)?)
    }

    /// [`Store::edges_of`], but only what holds at `instant` (ISO 8601). A source
    /// whose own statement does not hold then is not among an edge's sources.
    fn edges_at(&self, node: &str, instant: &str) -> Result<Vec<Edge>> {
        let mut records = self.relationships_of(node)?;
        records.retain(|r| r.claim.valid.holds_at(instant));
        collect_edges(records)
    }
}

/// Qualifiers are part of an edge's identity: two foreign keys to the same
/// table on different columns are two relationships, not one.
type EdgeKey = (String, String, String, String);
type Edges = BTreeMap<EdgeKey, Edge>;

fn edge_key(claim: &Claim) -> Result<EdgeKey> {
    let object = claim.object.entity().ok_or_else(|| StoreError::Invalid(format!("`{} {}` is not a relationship", claim.subject, claim.predicate)))?;
    Ok((claim.subject.clone(), claim.predicate.clone(), object.to_string(), canonical_text(&claim.qualifiers)?))
}

fn add_edge(edges: &mut Edges, key: EdgeKey, record: Record) {
    let (subject, predicate, object, _) = key.clone();
    let edge = edges.entry(key).or_insert_with(|| Edge { subject, predicate, object, qualifiers: record.claim.qualifiers, sources: Vec::new() });
    edge.sources.push(record.provenance);
}

fn collect_edges(records: Vec<Record>) -> Result<Vec<Edge>> {
    let mut edges = Edges::new();
    for record in records.into_iter().filter(|r| r.provenance.authority != Authority::Proposed) {
        add_edge(&mut edges, edge_key(&record.claim)?, record);
    }
    Ok(edges.into_values().collect())
}

/// Refuse a generation with a record attributed to another source or layer, or
/// with a validity that cannot be read.
/// Every backend calls this before it writes.
pub fn check_records(state: &SourceState, records: &[Record]) -> Result<()> {
    for record in records {
        if record.provenance.source_id != state.source_id || record.provenance.layer != state.layer {
            return Err(StoreError::Invalid(format!(
                "record attributed to `{}`/{:?} cannot be stored for source `{}`/{:?}",
                record.provenance.source_id, record.provenance.layer, state.source_id, state.layer
            )));
        }
        record.claim.valid.check().map_err(|e| StoreError::Invalid(format!("`{} {}`: {e}", record.claim.subject, record.claim.predicate)))?;
    }
    Ok(())
}

/// A boxed store is a store, so code can hold `Box<dyn Store>` and pass it on.
impl<S: Store + ?Sized> Store for Box<S> {
    fn replace_source(&mut self, state: &SourceState, records: &[Record]) -> Result<()> {
        (**self).replace_source(state, records)
    }
    fn remove_source(&mut self, source_id: &str) -> Result<()> {
        (**self).remove_source(source_id)
    }
    fn sources(&self) -> Result<Vec<SourceState>> {
        (**self).sources()
    }
    fn records_about(&self, id: &str) -> Result<Vec<Record>> {
        (**self).records_about(id)
    }
    fn records_with_predicate(&self, predicate: &str) -> Result<Vec<Record>> {
        (**self).records_with_predicate(predicate)
    }
    fn relationships_of(&self, node: &str) -> Result<Vec<Record>> {
        (**self).relationships_of(node)
    }
    fn subjects(&self) -> Result<Vec<String>> {
        (**self).subjects()
    }
    fn entity_exists(&self, id: &str) -> Result<bool> {
        (**self).entity_exists(id)
    }
    fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        (**self).search(query, limit)
    }
    fn put_proposal(&self, proposal: &StoredProposal) -> Result<()> {
        (**self).put_proposal(proposal)
    }
    fn proposal(&self, digest: &str) -> Result<Option<StoredProposal>> {
        (**self).proposal(digest)
    }
    fn proposals(&self, status: Option<ProposalStatus>) -> Result<Vec<StoredProposal>> {
        (**self).proposals(status)
    }
    fn set_proposal_status(&self, digest: &str, status: ProposalStatus) -> Result<()> {
        (**self).set_proposal_status(digest, status)
    }
    fn neighbors(&self, root: &str, depth: usize, max_edges: usize) -> Result<Neighborhood> {
        (**self).neighbors(root, depth, max_edges)
    }
    fn edges_of(&self, node: &str) -> Result<Vec<Edge>> {
        (**self).edges_of(node)
    }
    fn edges_at(&self, node: &str, instant: &str) -> Result<Vec<Edge>> {
        (**self).edges_at(node, instant)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_conforms() {
        conformance::run(&|| Box::new(MemoryStore::new()));
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn sqlite_conforms() {
        conformance::run(&|| Box::new(SqliteStore::open_in_memory().unwrap()));
    }
}
