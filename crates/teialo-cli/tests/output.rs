//! Output that is not a terminal stays what scripts and agents read: plain
//! lines and JSON, without styling (a terminal gets rs-rich; see src/ui.rs).

#![cfg(feature = "cli")]

use std::path::Path;
use std::process::{Command, Output};

fn teialo(root: &Path, args: &[&str]) -> Output {
    // Colour forced on for other tools must not reach a pipe here.
    Command::new(env!("CARGO_BIN_EXE_teialo")).arg("--root").arg(root).args(args).env("FORCE_COLOR", "1").output().unwrap()
}

#[test]
fn piped_output_is_plain_and_show_is_json() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let text = |args: &[&str]| {
        let out = teialo(root, args);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.contains(['\u{1b}', '─', '✓']), "{args:?}: {text}");
        text
    };
    assert!(text(&["init"]).starts_with("Created "));
    std::fs::write(
        root.join(".ontology/concepts.yaml"),
        "entities:\n  - id: concept:order\n    type: BusinessConcept\n    label: Order\n    definition: A confirmed purchase.\n",
    )
    .unwrap();
    let synced = text(&["sync"]);
    assert!(synced.starts_with("synced  repo                  3 records  sha256:"), "{synced}");
    assert!(synced.contains("wrote   digest           .teialo/context.md\n"), "{synced}");
    assert!(text(&["status"]).contains("pending proposals: 0\n"));
    assert!(text(&["search", "order"]).starts_with("concept:order "));
    for args in
        [&["show", "concept:order"][..], &["show", "concept:order", "--json"], &["neighbors", "concept:order"], &["neighbors", "concept:order", "--json"]]
    {
        serde_json::from_str::<serde_json::Value>(&text(args)).unwrap_or_else(|e| panic!("{args:?}: {e}"));
    }
    assert_eq!(text(&["proposals", "list"]), "");
}

#[test]
fn errors_are_plain_and_review_needs_a_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(teialo(root, &["init"]).status.success());
    let out = teialo(root, &["proposals", "review"]);
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(!out.status.success() && error.starts_with("error: `teialo proposals review` needs a terminal"), "{error}");
}
