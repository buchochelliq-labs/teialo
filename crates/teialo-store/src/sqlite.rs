//! The SQLite backend. Following dbt-skills ADR 0001 this is the baseline
//! retrieval engine.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use teialo_core::{Authority, Claim, Provenance, Record, vocab};

use crate::{ProposalStatus, Result, SearchHit, SourceState, Store, StoreError, StoredProposal, check_records};

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        StoreError::Backend(Box::new(error))
    }
}

/// The SQLite backend: one file holds every source's current generation, a
/// full-text index (FTS5) over entity text and pending proposals.
pub struct SqliteStore {
    conn: Connection,
}

/// Bump when a derived table changes shape, or claim ids do; see [`SqliteStore::init`].
const SCHEMA_VERSION: i64 = 2;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS sources (
    source_id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    layer TEXT NOT NULL,
    version TEXT,
    synced_at TEXT NOT NULL,
    record_count INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS records (
    id INTEGER PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES sources(source_id) ON DELETE CASCADE,
    claim_id TEXT NOT NULL,
    subject TEXT NOT NULL,
    predicate TEXT NOT NULL,
    object_entity TEXT,
    claim_json TEXT NOT NULL,
    provenance_json TEXT NOT NULL,
    UNIQUE (source_id, claim_id)
);
CREATE INDEX IF NOT EXISTS records_subject ON records(subject);
CREATE INDEX IF NOT EXISTS records_object ON records(object_entity) WHERE object_entity IS NOT NULL;
CREATE INDEX IF NOT EXISTS records_predicate ON records(predicate);
CREATE VIRTUAL TABLE IF NOT EXISTS entity_text USING fts5(entity_id UNINDEXED, id_text, body, tokenize = "porter unicode61");
CREATE TABLE IF NOT EXISTS proposals (
    digest TEXT PRIMARY KEY,
    status TEXT NOT NULL,
    created_at TEXT NOT NULL,
    payload_json TEXT NOT NULL
);
"#;

fn enum_text<T: Serialize>(value: &T) -> Result<String> {
    match serde_json::to_value(value)? {
        serde_json::Value::String(s) => Ok(s),
        other => Err(StoreError::Invalid(format!("expected string enum, got {other}"))),
    }
}

fn enum_parse<T: for<'de> Deserialize<'de>>(text: String) -> Result<T> {
    Ok(serde_json::from_value(serde_json::Value::String(text))?)
}

impl SqliteStore {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        let tx = conn.transaction()?;
        if version < SCHEMA_VERSION {
            // Derived indexes are rebuilt from records; records and proposals are kept.
            tx.execute_batch("DROP TABLE IF EXISTS entity_text;")?;
        }
        tx.execute_batch(SCHEMA)?;
        if version < SCHEMA_VERSION {
            recompute_claim_ids(&tx)?;
            rebuild_text_index(&tx)?;
            tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
        }
        tx.commit()?;
        Ok(Self { conn })
    }

    fn query_records(&self, sql: &str, param: &dyn rusqlite::ToSql) -> Result<Vec<Record>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([param], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        rows.map(|row| {
            let (claim, provenance) = row?;
            Ok(Record { claim: serde_json::from_str(&claim)?, provenance: serde_json::from_str(&provenance)? })
        })
        .collect()
    }

    fn fts(&self, expression: &str, limit: usize) -> Result<Vec<SearchHit>> {
        // Columns (`<asset id>#<column>`, see `vocab::whole`) rank after models and concepts: a model
        // has many columns, which would otherwise crowd the entities themselves out.
        let mut stmt = self.conn.prepare(
            "SELECT entity_id, bm25(entity_text, 4.0, 1.0) AS score FROM entity_text WHERE entity_text MATCH ?1 \
             ORDER BY instr(entity_id, '#') > 0 AND entity_id NOT LIKE 'https://%' AND entity_id NOT LIKE 'http://%' AND entity_id NOT LIKE 'urn:%', score, entity_id LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![expression, limit as i64], |row| Ok(SearchHit { id: row.get(0)?, score: -row.get::<_, f64>(1)? }))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}

/// Give every record the id its claim has now. Where one source's claims have
/// become the same claim, the first is kept, as when a source is stored.
fn recompute_claim_ids(tx: &Transaction) -> Result<()> {
    let rows: Vec<(i64, String)> = tx
        .prepare("SELECT id, claim_json FROM records ORDER BY id")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let mut update = tx.prepare("UPDATE OR IGNORE records SET claim_id = ?2 WHERE id = ?1")?;
    for (id, claim) in rows {
        let claim: Claim = serde_json::from_str(&claim)?;
        if update.execute(params![id, claim.id()])? == 0 {
            tx.execute("DELETE FROM records WHERE id = ?1", [id])?;
        }
    }
    Ok(())
}

impl Store for SqliteStore {
    fn replace_source(&mut self, state: &SourceState, records: &[Record]) -> Result<()> {
        check_records(state, records)?;
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM sources WHERE source_id = ?1", [&state.source_id])?;
        tx.execute(
            "INSERT INTO sources (source_id, kind, layer, version, synced_at, record_count) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![state.source_id, state.kind, enum_text(&state.layer)?, state.version, state.synced_at, records.len() as i64],
        )?;
        {
            let mut insert = tx.prepare(
                "INSERT OR IGNORE INTO records (source_id, claim_id, subject, predicate, object_entity, claim_json, provenance_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for r in records {
                insert.execute(params![
                    state.source_id,
                    r.claim.id(),
                    r.claim.subject,
                    r.claim.predicate,
                    r.claim.object.entity(),
                    serde_json::to_string(&r.claim)?,
                    serde_json::to_string(&r.provenance)?,
                ])?;
            }
        }
        rebuild_text_index(&tx)?;
        tx.commit()?;
        Ok(())
    }

    fn remove_source(&mut self, source_id: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM sources WHERE source_id = ?1", [source_id])?;
        rebuild_text_index(&tx)?;
        tx.commit()?;
        Ok(())
    }

    fn sources(&self) -> Result<Vec<SourceState>> {
        let mut stmt = self.conn.prepare("SELECT source_id, kind, layer, version, synced_at, record_count FROM sources ORDER BY source_id")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get(3)?, row.get(4)?, row.get::<_, i64>(5)?))
        })?;
        rows.map(|row| {
            let (source_id, kind, layer, version, synced_at, count) = row?;
            Ok(SourceState { source_id, kind, layer: enum_parse(layer)?, version, synced_at, record_count: count as usize })
        })
        .collect()
    }

    fn records_about(&self, id: &str) -> Result<Vec<Record>> {
        self.query_records("SELECT claim_json, provenance_json FROM records WHERE subject = ?1 ORDER BY id", &id)
    }

    fn records_with_predicate(&self, predicate: &str) -> Result<Vec<Record>> {
        self.query_records("SELECT claim_json, provenance_json FROM records WHERE predicate = ?1 ORDER BY id", &predicate)
    }

    fn relationships_of(&self, node: &str) -> Result<Vec<Record>> {
        self.query_records(
            "SELECT claim_json, provenance_json FROM records WHERE object_entity IS NOT NULL AND (subject = ?1 OR object_entity = ?1) ORDER BY id",
            &node,
        )
    }

    fn subjects(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT DISTINCT subject FROM records ORDER BY subject")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    fn entity_exists(&self, id: &str) -> Result<bool> {
        Ok(self.conn.query_row("SELECT EXISTS (SELECT 1 FROM records WHERE subject = ?1)", [id], |row| row.get(0))?)
    }

    fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let terms: Vec<String> = query.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).map(|t| format!("\"{}\"*", t.to_lowercase())).collect();
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let mut hits = self.fts(&terms.join(" AND "), limit)?;
        if hits.is_empty() && terms.len() > 1 {
            hits = self.fts(&terms.join(" OR "), limit)?;
        }
        Ok(hits)
    }

    fn put_proposal(&self, proposal: &StoredProposal) -> Result<()> {
        self.conn.execute(
            "INSERT INTO proposals (digest, status, created_at, payload_json) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(digest) DO NOTHING",
            params![proposal.digest, enum_text(&proposal.status)?, proposal.created_at, serde_json::to_string(&proposal.payload)?],
        )?;
        Ok(())
    }

    fn proposal(&self, digest: &str) -> Result<Option<StoredProposal>> {
        self.conn
            .query_row("SELECT digest, status, created_at, payload_json FROM proposals WHERE digest = ?1", [digest], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?))
            })
            .optional()?
            .map(|(digest, status, created_at, payload)| {
                Ok(StoredProposal { digest, status: enum_parse(status)?, created_at, payload: serde_json::from_str(&payload)? })
            })
            .transpose()
    }

    fn proposals(&self, status: Option<ProposalStatus>) -> Result<Vec<StoredProposal>> {
        let mut stmt = self.conn.prepare("SELECT digest FROM proposals ORDER BY created_at, digest")?;
        let digests: Vec<String> = stmt.query_map([], |row| row.get(0))?.collect::<std::result::Result<_, _>>()?;
        let mut out = Vec::new();
        for digest in digests {
            if let Some(p) = self.proposal(&digest)?
                && status.is_none_or(|s| s == p.status)
            {
                out.push(p);
            }
        }
        Ok(out)
    }

    fn set_proposal_status(&self, digest: &str, status: ProposalStatus) -> Result<()> {
        let changed = self.conn.execute("UPDATE proposals SET status = ?2 WHERE digest = ?1", params![digest, enum_text(&status)?])?;
        if changed == 0 {
            return Err(StoreError::Invalid(format!("unknown proposal {digest}")));
        }
        Ok(())
    }
}

/// Rebuild the search index from scratch. Fine at project scale; an
/// incremental index is a later optimisation.
fn rebuild_text_index(tx: &Transaction<'_>) -> Result<()> {
    tx.execute("DELETE FROM entity_text", [])?;
    let mut texts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    {
        let mut stmt = tx.prepare("SELECT DISTINCT subject FROM records")?;
        for subject in stmt.query_map([], |row| row.get::<_, String>(0))? {
            texts.entry(subject?).or_default();
        }
        let placeholders = vocab::SEARCHABLE.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
        let sql = format!("SELECT subject, claim_json, provenance_json FROM records WHERE predicate IN ({placeholders})");
        let mut stmt = tx.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(vocab::SEARCHABLE.iter()), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
        })?;
        for row in rows {
            let (subject, claim, provenance) = row?;
            let claim: Claim = serde_json::from_str(&claim)?;
            let provenance: Provenance = serde_json::from_str(&provenance)?;
            if provenance.authority == Authority::Proposed {
                continue;
            }
            if let Some(text) = claim.object.as_text() {
                texts.entry(subject).or_default().insert(text.to_string());
            }
        }
    }
    let mut insert = tx.prepare("INSERT INTO entity_text (entity_id, id_text, body) VALUES (?1, ?2, ?3)")?;
    for (id, body) in texts {
        insert.execute(params![id, id, body.into_iter().collect::<Vec<_>>().join("\n")])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use teialo_core::Layer;

    use super::*;

    #[test]
    fn upgrading_an_old_store_rebuilds_the_search_index() {
        let dir = std::env::temp_dir().join(format!("teialo-store-upgrade-{}", std::process::id()));
        let _ = std::fs::remove_file(&dir);
        {
            let conn = Connection::open(&dir).unwrap();
            conn.execute_batch(&SCHEMA.replace(r#", tokenize = "porter unicode61""#, "")).unwrap();
        }
        let state =
            SourceState { source_id: "core".into(), kind: "test".into(), layer: Layer::Central, version: None, synced_at: "now".into(), record_count: 1 };
        let record = Record {
            claim: Claim::literal("concept:customer", vocab::LABEL, "Customer"),
            provenance: Provenance::new("core", Layer::Central, Authority::Declared),
        };
        let mut store = SqliteStore::open(&dir).unwrap();
        store.replace_source(&state, &[record]).unwrap();
        drop(store);
        let store = SqliteStore::open(&dir).unwrap();
        assert_eq!(store.search("customers", 5).unwrap().len(), 1);
        let _ = std::fs::remove_file(&dir);
    }

    #[test]
    fn upgrading_an_old_store_gives_claims_their_new_ids_and_keeps_proposals() {
        let file = std::env::temp_dir().join(format!("teialo-store-claim-ids-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let old = [Claim::literal("a", "size", 1), Claim::literal("a", "size", 1.0), Claim::literal("a", "size", 2)];
        {
            let conn = Connection::open(&file).unwrap();
            conn.execute_batch(SCHEMA).unwrap();
            conn.execute("INSERT INTO sources VALUES ('core', 'test', 'central', NULL, 'now', 3)", []).unwrap();
            let provenance = serde_json::to_string(&Provenance::new("core", Layer::Central, Authority::Declared)).unwrap();
            for claim in &old {
                conn.execute(
                    "INSERT INTO records (source_id, claim_id, subject, predicate, claim_json, provenance_json) VALUES ('core', ?1, 'a', 'size', ?2, ?3)",
                    params![teialo_core::digest::canonical_digest(claim), serde_json::to_string(claim).unwrap(), provenance],
                )
                .unwrap();
            }
            conn.execute("INSERT INTO proposals VALUES ('abc', 'pending', 'now', '{}')", []).unwrap();
            conn.execute_batch("PRAGMA user_version = 1;").unwrap();
        }
        // Opened twice: the second time there is nothing left to do.
        for _ in 0..2 {
            let store = SqliteStore::open(&file).unwrap();
            let ids: Vec<String> =
                store.conn.prepare("SELECT claim_id FROM records ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
            assert_eq!(ids, [old[0].id(), old[2].id()], "one source stating a claim twice states it once");
            assert_eq!(store.records_about("a").unwrap()[0].claim, old[0]);
            assert_eq!(store.proposals(Some(ProposalStatus::Pending)).unwrap()[0].digest, "abc");
        }
        let _ = std::fs::remove_file(&file);
    }
}
