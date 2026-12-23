//! What each fixture's graph answers, compared with files written by the
//! implementation as it was before the data-modelling vocabulary moved out
//! of the code and into a pack (#7): with the pack, the answers are the same.
//!
//! The files are that implementation's but for three sentences reworded with
//! the move, as they named dbt, columns or grain: the digest's and the
//! index's introductions, and the wiki's note on observed facts.
//!
//! To write the files again: TEIALO_GOLDEN_WRITE=1 cargo test -p teialo-testkit --test golden

use std::path::PathBuf;

use teialo_testkit::Fixture;
use teialo_testkit::fixture::{fixture_not_built, ods_available, repo_root};
use teialo_workspace::digest::{DigestOptions, DigestStyle};
use teialo_workspace::graph::{ContextRequest, EntityRequest, Graph, IssueScope, OverviewRequest};

/// A source's version is a hash of all it holds, and each sync has its time
/// and its count of records: they differ between runs and between packs that
/// say the same.
fn stable(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let hex = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit() || ('a'..='f').contains(&c)).len();
        let bytes = rest.as_bytes();
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if hex >= 12 {
            out.push_str("<version>");
            rest = &rest[hex..];
        } else if bytes.len() > 19 && bytes[..4].iter().all(u8::is_ascii_digit) && bytes[4] == b'-' && bytes[10] == b'T' && bytes[13] == b':' {
            out.push_str("<time>");
            rest = rest[19..].trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == 'Z');
        } else if digits > 0 && rest[digits..].starts_with(" records") {
            out.push_str("<n>");
            rest = &rest[digits..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

fn answers(name: &str) -> String {
    let fixture = Fixture::new(name).unwrap();
    let workspace = fixture.workspace().unwrap();
    // Types and predicates are left out: a pack now says what its types are
    // for, which is a fact about the type that the files do not have.
    let store = workspace.open_store().unwrap();
    let schema_entry = |id: &str| {
        store.records_about(id).unwrap().iter().any(|r| {
            let claim = &r.claim;
            ["onto:behaviour", "onto:summary"].contains(&claim.predicate.as_str())
                || (claim.predicate == "onto:type" && matches!(claim.object.entity(), Some("onto:Type" | "onto:Predicate")))
        })
    };
    let ids: Vec<String> = store.subjects().unwrap().into_iter().filter(|id| !id.contains('#') && !schema_entry(id)).collect();
    drop(store);
    let graph = Graph::open(workspace).unwrap();
    // From the answer itself, so its fields are in the order it declares them.
    fn json<T: serde::Serialize>(value: T) -> String {
        serde_json::to_string_pretty(&value).unwrap()
    }
    let mut out = Vec::new();
    for (title, options) in [
        ("digest", DigestOptions::default()),
        ("digest, fixed issues too", DigestOptions { fixed_issues: true, ..Default::default() }),
        ("digest, small", DigestOptions { max_chars: 2_000, ..Default::default() }),
        ("digest, index", DigestOptions { style: DigestStyle::Index, ..Default::default() }),
        ("digest, index, small", DigestOptions { style: DigestStyle::Index, max_chars: 1_500, ..Default::default() }),
    ] {
        out.push(format!("===== {title}\n{}", graph.digest(&options).unwrap()));
    }
    out.push(format!("===== overview\n{}", json(graph.overview(OverviewRequest::default()).unwrap())));
    for id in &ids {
        let entity = graph.entity(EntityRequest { id: id.clone(), ..Default::default() }).unwrap();
        out.push(format!("===== entity {id}\n{}", json(entity)));
    }
    for chunk in ids.chunks(6) {
        for known_issues in [None, Some(IssueScope::All)] {
            let request = ContextRequest { ids: chunk.to_vec(), known_issues, ..Default::default() };
            out.push(format!("===== context {} {known_issues:?}\n{}", chunk.join(" "), json(graph.context(request).unwrap())));
        }
    }
    for hit in ["order", "revenue", "naming", "issue"] {
        let found = graph.search(teialo_workspace::graph::SearchRequest { query: hit.into(), ..Default::default() }).unwrap();
        out.push(format!("===== search {hit}\n{}", json(found)));
    }
    for (path, page) in graph.wiki_pages().unwrap() {
        out.push(format!("===== wiki {path}\n{page}"));
    }
    stable(&out.join("\n"))
}

fn golden(name: &str) {
    if !ods_available() {
        eprintln!("skipped: `ods` is not installed");
        return;
    }
    if let Some(why) = fixture_not_built(name) {
        eprintln!("skipped: {why}");
        return;
    }
    let path: PathBuf = repo_root().join("crates/teialo-testkit/tests/golden").join(format!("{name}.txt"));
    let now = answers(name);
    if std::env::var_os("TEIALO_GOLDEN_WRITE").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &now).unwrap();
        return;
    }
    let then = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    for (line, (now, then)) in now.lines().zip(then.lines()).enumerate() {
        assert_eq!(now, then, "{name}: line {} differs from {}", line + 1, path.display());
    }
    assert_eq!(now.lines().count(), then.lines().count(), "{name}: more or fewer lines than {}", path.display());
}

#[test]
fn jaffle() {
    golden("jaffle");
}

#[test]
fn saas() {
    golden("saas");
}

#[test]
fn shop() {
    golden("shop");
}

#[test]
fn paths() {
    golden("paths");
}

#[test]
fn wiki() {
    golden("wiki");
}

#[test]
fn wide() {
    golden("wide");
}
