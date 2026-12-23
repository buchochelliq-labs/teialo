//! The in-memory and SQLite backends give the same answers for real
//! workspaces, down to the order of search results. (The conformance suite in
//! `teialo-store` checks each one alone; CI also runs every test here with
//! `TEIALO_TEST_STORE` set to each.)

#![cfg(feature = "sessions")]

use std::collections::BTreeSet;

use teialo_core::vocab;
use teialo_store::{MemoryStore, SqliteStore, Store};
use teialo_testkit::Fixture;
use teialo_testkit::fixture::ods_available;

/// The records of a fixture, in both backends.
fn both(name: &str) -> (MemoryStore, SqliteStore) {
    let fixture = Fixture::new(name).unwrap();
    let synced = fixture.workspace().unwrap().open_store().unwrap();
    let (mut memory, mut sqlite) = (MemoryStore::new(), SqliteStore::open_in_memory().unwrap());
    let mut records = Vec::new();
    for subject in synced.subjects().unwrap() {
        records.extend(synced.records_about(&subject).unwrap());
    }
    for state in synced.sources().unwrap() {
        let own: Vec<_> = records.iter().filter(|r| r.provenance.source_id == state.source_id).cloned().collect();
        memory.replace_source(&state, &own).unwrap();
        sqlite.replace_source(&state, &own).unwrap();
    }
    (memory, sqlite)
}

#[test]
fn both_backends_answer_alike() {
    let fixtures = ["paths", "wiki", "saas"];
    for name in fixtures.into_iter().filter(|name| *name != "saas" || ods_available()) {
        let (memory, sqlite) = both(name);
        let subjects = memory.subjects().unwrap();
        assert!(!subjects.is_empty(), "{name}");
        assert_eq!(subjects, sqlite.subjects().unwrap(), "{name}");
        for id in &subjects {
            assert_eq!(memory.records_about(id).unwrap(), sqlite.records_about(id).unwrap(), "{name}: {id}");
            assert_eq!(memory.edges_of(id).unwrap(), sqlite.edges_of(id).unwrap(), "{name}: {id}");
        }

        // Every label and alias, every word of one, and the start of each word.
        let mut queries = BTreeSet::new();
        for predicate in [vocab::LABEL, vocab::ALIAS] {
            for record in memory.records_with_predicate(predicate).unwrap() {
                let text = record.claim.object.as_text().unwrap_or_default().to_string();
                for word in text.split_whitespace() {
                    queries.insert(word.to_string());
                    queries.insert(word.chars().take(3).collect());
                }
                queries.insert(text);
            }
        }
        assert!(queries.len() > 10, "{name}");
        for query in &queries {
            let (ours, theirs) = (memory.search(query, 10).unwrap(), sqlite.search(query, 10).unwrap());
            let close = ours.len() == theirs.len() && ours.iter().zip(&theirs).all(|(a, b)| a.id == b.id && (a.score - b.score).abs() < 1e-9);
            assert!(close, "{name}: `{query}`\nmemory {ours:?}\nsqlite {theirs:?}");
        }
    }
}
