//! `teialo meanings`, from a script's side.

#![cfg(feature = "cli")]

use std::path::Path;
use std::process::Command;

fn teialo(root: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_teialo")).arg("--root").arg(root).args(args).output().unwrap();
    (output.status.success(), format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)))
}

#[test]
fn a_team_lists_and_chooses_what_a_word_means() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(teialo(root, &["init"]).0);
    let pack = "types: [{ id: Word }]\nbehaviours: [{ section: Words, types: [Word], meanings: { of: meaning_of } }]\nentities: [{ id: word:client, type: Word }, { id: word:buyer, type: Word }, { id: word:payer, type: Word }]\n";
    std::fs::write(root.join(".ontology/words.yaml"), pack).unwrap();
    assert!(teialo(root, &["sync"]).0);
    assert!(teialo(root, &["meanings"]).1.contains("No word has several meanings"));
    for meaning in ["word:buyer", "word:payer"] {
        let (ok, said) = teialo(root, &["add", meaning, "meaning_of", "word:client", "--yes", "--by", "Ada"]);
        assert!(ok, "{said}");
    }
    let (_, listed) = teialo(root, &["meanings"]);
    assert!(listed.contains("ask the user") && listed.contains("- word:buyer") && listed.contains("- word:payer"), "{listed}");
    let (ok, said) = teialo(root, &["meanings", "use", "word:client", "word:payer"]);
    assert!(ok && said.contains("meanings.yaml"), "{said}");
    assert!(teialo(root, &["meanings"]).1.contains("* word:payer"));
    let (ok, said) = teialo(root, &["meanings", "use", "word:client", "word:other"]);
    assert!(!ok && said.contains("is not a meaning of"), "{said}");
    assert!(teialo(root, &["meanings", "reset", "word:client"]).0);
    assert!(!teialo(root, &["meanings"]).1.contains("* "));
}
