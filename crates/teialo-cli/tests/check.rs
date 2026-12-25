//! `teialo check` and accepting with a correction, from a script's side.

#![cfg(feature = "cli")]

use std::path::Path;
use std::process::{Command, Output};

use teialo_workspace::Workspace;
use teialo_workspace::graph::Graph;

fn teialo(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_teialo")).arg("--root").arg(root).args(args).output().unwrap()
}

fn said(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

#[test]
fn a_fact_is_flagged_when_its_code_changes_until_a_person_confirms_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(teialo(root, &["init"]).status.success());
    std::fs::write(root.join("orders.sql"), "select *\nfrom orders\nwhere paid\n").unwrap();
    assert!(teialo(root, &["sync"]).status.success());
    let request = serde_json::json!({
        "subject": "concept:order", "predicate": "rule", "object": { "literal": "Paid only" }, "rationale": "The filter",
        "evidence": [{ "file": "orders.sql", "lines": "3", "basis": "worked_out" }],
    });
    let digest = Graph::open(Workspace::load(root).unwrap()).unwrap().propose(serde_json::from_value(request).unwrap()).unwrap().digest;
    let listed = said(&teialo(root, &["proposals", "list"]));
    assert!(listed.contains("code: orders.sql:3 · worked out from the code"), "{listed}");
    let accepted = teialo(root, &["proposals", "accept", &digest, "--by", "Ada", "--value", "Only paid orders count"]);
    assert!(accepted.status.success(), "{}", said(&accepted));

    let fine = teialo(root, &["check"]);
    assert!(fine.status.success() && said(&fine).contains("none of it needs another look"), "{}", said(&fine));
    std::fs::write(root.join("orders.sql"), "select *\nfrom orders\nwhere paid or due\n").unwrap();
    let changed = teialo(root, &["check"]);
    assert_eq!(changed.status.code(), Some(1));
    let text = said(&changed);
    assert!(text.contains(&digest) && text.contains("Only paid orders count") && text.contains("orders.sql:3") && text.contains("CHANGED"), "{text}");
    let confirmed = teialo(root, &["check", "--confirm", &digest, "--by", "Grace"]);
    assert!(confirmed.status.success(), "{}", said(&confirmed));
    assert!(teialo(root, &["check"]).status.success());
}
