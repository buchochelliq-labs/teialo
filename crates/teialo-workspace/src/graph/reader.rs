//! What one reader may see.
//!
//! A host states a fact's scope when it gives the fact; a [`Reader`] says
//! which scopes one person holds. [`super::Graph::for_reader`] then answers
//! from a copy of the graph that holds only what that reader may see, so no
//! question, however it is asked, can return the rest.

use std::collections::{BTreeMap, BTreeSet};

use teialo_core::{Claim, Object, Record, vocab};
use teialo_store::{MemoryStore, SourceState, Store};

use super::Result;
use crate::proposals::ProposalRequest;

/// Who is reading. The host writes it: Teialo gives scopes no meaning.
pub trait Reader: Send + Sync {
    /// Whether the reader may see a fact with this scope: the names its
    /// source gave it, never empty.
    fn may_read(&self, scope: &[String]) -> bool;
}

impl<F: Fn(&[String]) -> bool + Send + Sync> Reader for F {
    fn may_read(&self, scope: &[String]) -> bool {
        self(scope)
    }
}

/// A reader who holds a set of scopes, and may see a fact when they hold
/// every scope it names.
#[derive(Clone, Debug, Default)]
pub struct Grants(BTreeSet<String>);

impl Grants {
    pub fn new<S: Into<String>>(scopes: impl IntoIterator<Item = S>) -> Self {
        Self(scopes.into_iter().map(Into::into).collect())
    }
}

impl Reader for Grants {
    fn may_read(&self, scope: &[String]) -> bool {
        scope.iter().all(|name| self.0.contains(name))
    }
}

/// The scope a value states: a name or a list of names. `None` when it is
/// anything else, which nobody may read: a scope that cannot be understood
/// must not open what it was meant to close.
fn names(value: &serde_json::Value) -> Option<Vec<String>> {
    let names: Vec<String> = match value {
        serde_json::Value::String(name) => vec![name.clone()],
        serde_json::Value::Array(items) => items.iter().map(|item| item.as_str().map(str::to_string)).collect::<Option<_>>()?,
        _ => return None,
    };
    (!names.is_empty() && names.iter().all(|name| !name.trim().is_empty())).then_some(names)
}

fn allows(reader: &dyn Reader, value: &serde_json::Value) -> bool {
    names(value).is_some_and(|scope| reader.may_read(&scope))
}

/// The entities a reader may not see: those with a scope the reader does not
/// hold. Everything about them is withheld, and so is every relationship to
/// them and every part of them (`<entity>#<part>`).
struct Hidden(BTreeSet<String>);

impl Hidden {
    fn find(store: &dyn Store, reader: &dyn Reader) -> Result<Self> {
        let scoped = store.records_with_predicate(vocab::SCOPE)?;
        Ok(Self(scoped.into_iter().filter(|r| !matches!(&r.claim.object, Object::Literal(scope) if allows(reader, scope))).map(|r| r.claim.subject).collect()))
    }

    fn entity(&self, id: &str) -> bool {
        self.0.contains(id) || id.split_once('#').is_some_and(|(whole, _)| self.0.contains(whole))
    }

    /// Whether the reader may see `claim`: its own scope, its subject and the
    /// entity it points to.
    fn shows(&self, reader: &dyn Reader, claim: &Claim) -> bool {
        !self.entity(&claim.subject)
            && !matches!(&claim.object, Object::Entity(target) if self.entity(target))
            && claim.qualifiers.get(vocab::SCOPE).is_none_or(|scope| allows(reader, scope))
    }
}

/// A copy of `store` with only what `reader` may see, and how many facts were
/// withheld. Scopes themselves are left out: a reader learns no scope's name.
pub(super) fn visible(store: &dyn Store, reader: &dyn Reader) -> Result<(MemoryStore, usize)> {
    let hidden = Hidden::find(store, reader)?;
    let mut by_source: BTreeMap<String, Vec<Record>> = BTreeMap::new();
    let mut withheld = 0;
    for subject in store.subjects()? {
        for mut record in store.records_about(&subject)? {
            if !hidden.shows(reader, &record.claim) {
                withheld += 1;
            } else if record.claim.predicate != vocab::SCOPE {
                record.claim.qualifiers.remove(vocab::SCOPE);
                by_source.entry(record.provenance.source_id.clone()).or_default().push(record);
            }
        }
    }
    let mut copy = MemoryStore::new();
    for state in store.sources()? {
        let records = by_source.remove(&state.source_id).unwrap_or_default();
        copy.replace_source(&SourceState { record_count: records.len(), ..state }, &records)?;
    }
    for mut proposal in store.proposals(None)? {
        // One that cannot be read as a request is nobody's to see, and neither
        // is one that would set a scope. As with records, a scope's name is
        // left out of what is shown.
        let Ok(mut request) = serde_json::from_value::<ProposalRequest>(proposal.payload.clone()) else { continue };
        if request.predicate != vocab::SCOPE && hidden.shows(reader, &request.claim()) {
            if request.qualifiers.remove(vocab::SCOPE).is_some() {
                proposal.payload = serde_json::to_value(&request)?;
            }
            copy.put_proposal(&proposal)?;
        }
    }
    Ok((copy, withheld))
}
