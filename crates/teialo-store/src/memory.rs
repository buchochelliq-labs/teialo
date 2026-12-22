//! The in-memory backend: the reference implementation of [`Store`], with no
//! files and no C code.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use teialo_core::Record;

use crate::text::TextIndex;
use crate::{ProposalStatus, Result, SearchHit, SourceState, Store, StoreError, StoredProposal, check_attribution};

/// Records held in memory. Clones share the same records, as two connections
/// to one database file do; they are gone when the last clone is dropped.
#[derive(Clone, Default)]
pub struct MemoryStore {
    inner: Arc<RwLock<Inner>>,
}

#[derive(Default)]
struct Inner {
    sources: BTreeMap<String, SourceState>,
    /// Each source's records; the source replaced last comes last.
    generations: Vec<(String, Vec<Arc<Record>>)>,
    index: Index,
    proposals: BTreeMap<String, StoredProposal>,
}

/// Lookups derived from the generations, rebuilt whenever one changes. Fine at
/// project scale, like the SQLite backend's text index.
#[derive(Default)]
struct Index {
    subject: BTreeMap<String, Vec<Arc<Record>>>,
    predicate: HashMap<String, Vec<Arc<Record>>>,
    /// Relationships by the entities at either end.
    node: HashMap<String, Vec<Arc<Record>>>,
    text: TextIndex,
}

impl Index {
    fn build(generations: &[(String, Vec<Arc<Record>>)]) -> Self {
        let mut index = Self::default();
        for record in generations.iter().flat_map(|(_, records)| records) {
            let claim = &record.claim;
            index.subject.entry(claim.subject.clone()).or_default().push(record.clone());
            index.predicate.entry(claim.predicate.clone()).or_default().push(record.clone());
            if let Some(object) = claim.object.entity() {
                index.node.entry(claim.subject.clone()).or_default().push(record.clone());
                if object != claim.subject {
                    index.node.entry(object.to_string()).or_default().push(record.clone());
                }
            }
        }
        index.text = TextIndex::build(&index.subject);
        index
    }
}

fn owned(records: Option<&Vec<Arc<Record>>>) -> Vec<Record> {
    records.into_iter().flatten().map(|r| (**r).clone()).collect()
}

fn poisoned<T>(_: T) -> StoreError {
    StoreError::Invalid("the in-memory store was left inconsistent by a panic".into())
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn read(&self) -> Result<RwLockReadGuard<'_, Inner>> {
        self.inner.read().map_err(poisoned)
    }

    fn write(&self) -> Result<RwLockWriteGuard<'_, Inner>> {
        self.inner.write().map_err(poisoned)
    }
}

impl Store for MemoryStore {
    fn replace_source(&mut self, state: &SourceState, records: &[Record]) -> Result<()> {
        check_attribution(state, records)?;
        let mut seen = std::collections::HashSet::new();
        let records: Vec<Arc<Record>> = records.iter().filter(|r| seen.insert(r.claim.id())).cloned().map(Arc::new).collect();
        let mut inner = self.write()?;
        inner.generations.retain(|(id, _)| *id != state.source_id);
        inner.generations.push((state.source_id.clone(), records));
        // `seen` drops repeated claims, but the count is what the source gave.
        inner.sources.insert(state.source_id.clone(), state.clone());
        inner.index = Index::build(&inner.generations);
        Ok(())
    }

    fn remove_source(&mut self, source_id: &str) -> Result<()> {
        let mut inner = self.write()?;
        if inner.sources.remove(source_id).is_some() {
            inner.generations.retain(|(id, _)| id != source_id);
            inner.index = Index::build(&inner.generations);
        }
        Ok(())
    }

    fn sources(&self) -> Result<Vec<SourceState>> {
        Ok(self.read()?.sources.values().cloned().collect())
    }

    fn records_about(&self, id: &str) -> Result<Vec<Record>> {
        Ok(owned(self.read()?.index.subject.get(id)))
    }

    fn records_with_predicate(&self, predicate: &str) -> Result<Vec<Record>> {
        Ok(owned(self.read()?.index.predicate.get(predicate)))
    }

    fn relationships_of(&self, node: &str) -> Result<Vec<Record>> {
        Ok(owned(self.read()?.index.node.get(node)))
    }

    fn subjects(&self) -> Result<Vec<String>> {
        Ok(self.read()?.index.subject.keys().cloned().collect())
    }

    fn entity_exists(&self, id: &str) -> Result<bool> {
        Ok(self.read()?.index.subject.contains_key(id))
    }

    fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        Ok(self.read()?.index.text.search(query, limit))
    }

    fn put_proposal(&self, proposal: &StoredProposal) -> Result<()> {
        self.write()?.proposals.entry(proposal.digest.clone()).or_insert_with(|| proposal.clone());
        Ok(())
    }

    fn proposal(&self, digest: &str) -> Result<Option<StoredProposal>> {
        Ok(self.read()?.proposals.get(digest).cloned())
    }

    fn proposals(&self, status: Option<ProposalStatus>) -> Result<Vec<StoredProposal>> {
        let mut out: Vec<StoredProposal> = self.read()?.proposals.values().filter(|p| status.is_none_or(|s| s == p.status)).cloned().collect();
        out.sort_by(|a, b| (&a.created_at, &a.digest).cmp(&(&b.created_at, &b.digest)));
        Ok(out)
    }

    fn set_proposal_status(&self, digest: &str, status: ProposalStatus) -> Result<()> {
        let mut inner = self.write()?;
        let proposal = inner.proposals.get_mut(digest).ok_or_else(|| StoreError::Invalid(format!("unknown proposal {digest}")))?;
        proposal.status = status;
        Ok(())
    }
}
