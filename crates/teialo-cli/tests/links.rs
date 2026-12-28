//! `teialo links`, from a script's side.

#![cfg(feature = "cli")]

use std::path::Path;
use std::process::Command;

fn teialo(root: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_teialo")).arg("--root").arg(root).args(args).output().unwrap();
    (output.status.success(), format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)))
}

const WORDS: &str = "types: [{ id: Word, maps_to: 'skos:Concept' }, { id: List }]
predicates: [{ id: same_as, maps_to: 'skos:exactMatch', cardinality: many }, { id: close_to, maps_to: 'skos:closeMatch', cardinality: many }]
behaviours: [{ section: Words, types: [Word], glossary: {} }, { section: Lists, types: [List], links: { terms_in: listed_in, same: same_as, close: close_to } }]
";

/// A glossary of its own, with one term.
fn glossary(root: &Path, name: &str, relation: &str) {
    std::fs::create_dir_all(root.join(name)).unwrap();
    let pack = format!(
        "entities: [{{ id: 'list:{name}', type: List, label: {name} }}, {{ id: '{name}:client', type: Word, label: Client, definition: What {name} says, relations: [{{ predicate: listed_in, target: 'list:{name}' }}{relation}] }}]\n"
    );
    std::fs::write(root.join(name).join("pack.yaml"), pack).unwrap();
}

fn sources(root: &Path, names: &[&str]) {
    let mut config = String::from("[[source]]\nid = \"repo\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \".ontology\"\n");
    for name in names {
        config += &format!("\n[[source]]\nid = \"{name}\"\nlayer = \"central\"\nkind = \"pack\"\npath = \"{name}\"\n");
    }
    std::fs::write(root.join("teialo.toml"), config).unwrap();
}

#[test]
fn links_are_suggested_confirmed_shared_and_marked_when_broken() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join(".ontology")).unwrap();
    std::fs::write(root.join(".ontology/words.yaml"), WORDS).unwrap();
    glossary(root, "sales", "");
    glossary(root, "finance", "");
    glossary(root, "group", ", { predicate: same_as, target: 'sales:client' }");
    sources(root, &["sales", "finance", "group"]);
    assert!(!teialo(root, &["links", "suggest"]).0, "nothing to compare yet");
    assert!(teialo(root, &["sync"]).0);
    assert!(teialo(root, &["links"]).1.contains("group:client  same as  sales:client"));

    let (ok, said) = teialo(root, &["links", "suggest"]);
    assert!(ok && said.contains("Suggested 2 links. Nothing is linked until you accept it."), "{said}");
    assert!(teialo(root, &["links", "suggest"]).1.contains("No new links to suggest"));
    let (_, listed) = teialo(root, &["proposals", "list"]);
    assert!(listed.contains("term: finance:client \"Client\" (finance): What finance says"), "{listed}");
    let digests: Vec<&str> = listed.lines().filter(|l| !l.starts_with(' ')).collect();
    assert_eq!(digests.len(), 2, "{listed}");

    // As the same, it would join three terms: that needs a yes.
    let (ok, said) = teialo(root, &["proposals", "accept", digests[0], "--by", "Ada", "--as", "same"]);
    assert!(!ok && said.contains("3 terms would all mean the same") && said.contains("sales:client"), "{said}");
    let (ok, said) = teialo(root, &["proposals", "accept", digests[0], "--by", "Ada", "--as", "same", "--yes"]);
    assert!(ok, "{said}");
    let (ok, said) = teialo(root, &["proposals", "accept", digests[1], "--by", "Ada"]);
    assert!(ok, "{said}");

    let (ok, said) = teialo(root, &["export", "--format", "sssom"]);
    assert!(ok && said.contains("skos:exactMatch") && said.contains("\tAda\t") && said.contains("SSSOM asks for a licence"), "{said}");

    sources(root, &["finance", "group"]);
    let (_, said) = teialo(root, &["sync"]);
    assert!(said.contains("a link is broken: ") && said.contains("No source here describes sales:client any more."), "{said}");
    let (_, said) = teialo(root, &["links"]);
    assert!(said.lines().next().unwrap().ends_with("BROKEN"), "{said}");
    assert!(!teialo(root, &["sync"]).1.contains("a link is broken"), "said once");
}
