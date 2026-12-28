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
fn a_skos_glossary_comes_in_and_goes_out() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let glossary = "@prefix skos: <http://www.w3.org/2004/02/skos/core#> .\n<https://a.example.com/churn> a skos:Concept ; skos:prefLabel \"Churn\"@en, \"Abwanderung\"@de .\n";
    std::fs::write(root.join("in.ttl"), glossary).unwrap();
    std::fs::write(root.join("teialo.toml"), "[[source]]\nid = \"other\"\nlayer = \"central\"\nkind = \"skos\"\npath = \"in.ttl\"\n").unwrap();
    let synced = teialo(root, &["sync"]);
    let told = String::from_utf8(synced.stderr).unwrap();
    assert!(synced.status.success() && told.contains("warning: other: left out 1 text in other languages (de 1)"), "{told}");
    let out = teialo(root, &["export", "--format", "skos"]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.ends_with("<https://a.example.com/churn>\n    a skos:Concept ;\n    skos:prefLabel \"Churn\" .\n"), "{text}");
    let written = teialo(root, &["export", "--format", "skos", "--out", root.join("out.ttl").to_str().unwrap()]);
    let said = String::from_utf8(written.stdout).unwrap();
    assert!(said.contains("exported terms                 1\n") && root.join("out.ttl").is_file(), "{said}");
}

#[test]
fn a_dcat_catalog_comes_in_and_goes_out() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let pack = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packs/catalog-glossary");
    let source = |id: &str, kind: &str, path: &str| format!("[[source]]\nid = \"{id}\"\nlayer = \"central\"\nkind = \"{kind}\"\npath = \"{path}\"\n");
    std::fs::create_dir(root.join("own")).unwrap();
    std::fs::write(
        root.join("own/facts.yaml"),
        "entities:\n  - { id: table:trips, type: DataAsset, label: trips, properties: { owned_by: Transport }, relations: [{ predicate: has_column, target: table:trips#at }] }\n  - { id: concept:fare, type: BusinessConcept, label: Fare }\n",
    )
    .unwrap();
    std::fs::write(root.join("in.ttl"), "@prefix dcat: <http://www.w3.org/ns/dcat#> .\n@prefix dct: <http://purl.org/dc/terms/> .\n<https://a.example.com/c> a dcat:Catalog ; dct:title \"City\" ; dcat:dataset <https://a.example.com/d> .\n<https://a.example.com/d> a dcat:Dataset ; dct:title \"Trips\" ; dct:temporal [ dcat:startDate \"2026\" ] .\n").unwrap();
    std::fs::write(root.join("teialo.toml"), source("city", "dcat", "in.ttl") + &source("words", "pack", pack) + &source("own", "pack", "own")).unwrap();
    let synced = teialo(root, &["sync"]);
    let told = String::from_utf8(synced.stderr).unwrap();
    assert!(synced.status.success() && told.contains("(blank nodes): dcterms:temporal 1"), "{told}");
    let out = teialo(root, &["export", "--format", "dcat"]);
    let (text, told) = (String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap());
    assert!(text.contains("dcat:catalog <https://a.example.com/c> ;") && text.contains("dcat:dataset <https://a.example.com/d>"), "{text}");
    for said in ["DCAT has no word for owned_by 1", "such as columns: has_column 1", "left out 1 term that no dataset uses"] {
        assert!(told.contains(said), "{said}\n{told}");
    }
    let written = teialo(root, &["export", "--format", "dcat", "--out", root.join("out.ttl").to_str().unwrap()]);
    let said = String::from_utf8(written.stdout).unwrap();
    assert!(said.contains("exported catalogs              1\nexported datasets              2\n"), "{said}");
    // A catalog may list services alone.
    std::fs::write(root.join("in.ttl"), "@prefix dcat: <http://www.w3.org/ns/dcat#> .\n@prefix dct: <http://purl.org/dc/terms/> .\n<https://a.example.com/api> a dcat:DataService ; dct:title \"API\" .\n").unwrap();
    std::fs::write(root.join("teialo.toml"), source("city", "dcat", "in.ttl")).unwrap();
    assert!(teialo(root, &["sync"]).status.success());
    let alone = teialo(root, &["export", "--format", "dcat", "--source", "city"]);
    assert!(alone.status.success(), "{}", String::from_utf8_lossy(&alone.stderr));
}

#[test]
fn a_data_contract_comes_in_and_a_draft_goes_out() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let pack = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packs/catalog-glossary");
    let source = |id: &str, kind: &str, path: &str| format!("[[source]]\nid = \"{id}\"\nlayer = \"central\"\nkind = \"{kind}\"\npath = \"{path}\"\n");
    let contract = "apiVersion: v3.2.0\nkind: DataContract\nid: rides\nversion: 1.0.0\nstatus: active\nschema:\n  - name: trips\n    quality: [{ metric: rowCount }]\n    properties: [{ name: at, logicalType: timestamp }]\n  - name: fares\n";
    std::fs::write(root.join("rides.odcs.yaml"), contract).unwrap();
    std::fs::write(root.join("teialo.toml"), source("contracts", "odcs", "rides.odcs.yaml") + &source("words", "pack", pack)).unwrap();
    let synced = teialo(root, &["sync"]);
    let told = String::from_utf8(synced.stderr).unwrap();
    assert!(synced.status.success() && told.contains("no word for: quality 1."), "{told}");
    let file = root.join("draft.odcs.yaml");
    let written = teialo(root, &["export", "--format", "odcs", "--about", "trips", "--out", file.to_str().unwrap()]);
    let (said, told) = (String::from_utf8(written.stdout).unwrap(), String::from_utf8(written.stderr).unwrap());
    assert!(said.contains("exported tables                1\n") && said.contains("a draft contract for 1 table to"), "{said}");
    assert!(told.contains("this is a start, not a contract. Still to add by a person: who answers for the data (`team`);"), "{told}");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("status: draft") && text.contains("name: trips") && !text.contains("fares"), "{text}");
    // What it says before is kept when a contract cannot be read.
    std::fs::write(root.join("rides.odcs.yaml"), contract.replace("v3.2.0", "v2.2.2")).unwrap();
    let refused = String::from_utf8(teialo(root, &["sync"]).stderr).unwrap();
    assert!(refused.contains("it is in ODCS `v2.2.2`, and only version 3 can be read"), "{refused}");
    for (args, expected) in [(["--about", "trips"], "--about works with --format odcs"), (["--format", "skos"], "there are no terms")] {
        let failed = teialo(root, &[&["export"], &args[..]].concat());
        assert!(!failed.status.success() && String::from_utf8_lossy(&failed.stderr).contains(expected), "{failed:?}");
    }
}

#[test]
fn a_source_is_published_and_borrowed() {
    let dir = tempfile::tempdir().unwrap();
    let team = |name: &str| {
        let root = dir.path().join(name);
        std::fs::create_dir(&root).unwrap();
        assert!(teialo(&root, &["init"]).status.success());
        let config = std::fs::read_to_string(root.join("teialo.toml")).unwrap();
        std::fs::write(root.join("teialo.toml"), format!("{config}\n[team]\nname = \"{name}\"\nshared = \"../shared\"\n")).unwrap();
        std::fs::write(root.join(".ontology/terms.yaml"), format!("entities: [{{ id: term:churn, label: Churn, definition: By {name}. }}]\n")).unwrap();
        assert!(teialo(&root, &["sync"]).status.success());
        root
    };
    let (sales, finance) = (team("Sales"), team("Finance"));
    std::fs::create_dir(dir.path().join("shared")).unwrap();
    let said = |root: &Path, args: &[&str]| {
        let out = teialo(root, args);
        (out.status.success(), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    };

    // Nobody can be asked here, so nothing is written unless told to.
    let (ok, out, err) = said(&sales, &["publish", "repo"]);
    assert!(!ok && out.contains("No kind given: 1 (Churn)") && err.contains("cannot be recalled") && err.contains("nothing was published"), "{out}{err}");
    assert!(!dir.path().join("shared/sales").exists());
    let (ok, out, err) = said(&sales, &["publish", "repo", "--yes"]);
    assert!(ok && out.contains("Published 2 facts as version 1 of sales/repo"), "{out}{err}");
    let (_, out, _) = said(&sales, &["publish", "repo", "--yes"]);
    assert!(out.contains("nothing to publish"), "{out}");

    let (_, out, _) = said(&finance, &["borrow"]);
    assert!(out.starts_with("sales/repo") && out.contains("not borrowed"), "{out}");
    let (ok, out, err) = said(&finance, &["borrow", "sales/repo"]);
    assert!(!ok && out.contains("the same id means the same thing: term:churn") && err.contains("would disagree on term:churn"), "{out}{err}");
    let (ok, out, err) = said(&finance, &["borrow", "sales/repo", "--yes"]);
    assert!(ok && out.contains("Borrowed 2 facts from Sales (version 1"), "{out}{err}");
    let (_, out, _) = said(&finance, &["show", "term:churn"]);
    assert!(out.contains("By Sales.") && out.contains("By Finance.") && out.contains("\"attributed_to\": \"Sales\""), "{out}");
    let (_, out, _) = said(&finance, &["borrow"]);
    assert!(out.contains("  borrowed\n"), "{out}");

    // What Finance says of it goes back to Sales.
    let (ok, _, err) = said(&finance, &["feedback", "check", "Churn", "colour"]);
    assert!(!ok && err.contains("It says: definition, label"), "{err}");
    let challenge = ["feedback", "challenge", "Churn", "definition", "Pauses do not count"];
    let (ok, out, err) = said(&finance, &challenge);
    assert!(!ok && out.contains("By Sales. (sales/repo)") && err.contains("nothing was said"), "{out}{err}");
    assert!(said(&finance, &[&challenge[..], &["--yes"]].concat()).0);
    let (ok, out, err) = said(&finance, &["feedback", "rate", "Churn", "definition", "--helped"]);
    assert!(ok && out.contains("stays on this machine"), "{out}{err}");
    let (ok, out, err) = said(&finance, &["feedback", "send", "--yes"]);
    assert!(ok && out.contains("1 fact from `sales/repo`: given to agents 0 times, rated 1 time"), "{out}{err}");
    assert!(said(&sales, &["sync"]).0);
    let (ok, out, err) = said(&sales, &["impact"]);
    assert!(ok && out.starts_with("term:churn definition  Finance  given 0 times  people: helped 1 of 1  challenged as wrong: Pauses do not count\n"), "{out}");
    assert!(err.contains("1 challenged fact waits for your answer"), "{err}");
    let (ok, out, err) = said(&sales, &["feedback", "keep", "Churn", "definition", "They do for us", "--yes"]);
    assert!(ok, "{out}{err}");
    assert!(said(&finance, &["sync"]).0);
    assert!(said(&finance, &["feedback"]).1.contains("kept: They do for us"));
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

#[test]
fn facts_are_added_from_the_command_line_and_from_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run = |args: &[&str]| {
        let out = teialo(root, args);
        (out.status.success(), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    };
    let one = ["add", "Refund policy", "Applies to", "Orders under 30 days old", "--kind", "Policy", "--by", "Ada"];
    assert!(run(&["init"]).0);
    assert!(run(&one).2.contains("run `teialo sync` first"));
    assert!(run(&["sync"]).0);
    let added = root.join(".ontology/added.yaml");

    // Nobody can be asked here, so it only shows what it would do.
    let (ok, shown, error) = run(&one);
    assert!(!ok && error.contains("--yes") && !added.exists(), "{error}");
    assert_eq!(shown, "policy:refund-policy  applies_to  Orders under 30 days old  (new Policy; new kind of thing: Policy; new kind of fact: Applies to)\n");
    assert!(run(&[&one[..], &["--dry-run"]].concat()).0 && !added.exists());
    let (ok, shown, _) = run(&[&one[..], &["--yes"]].concat());
    assert!(ok && shown.ends_with("Added 1 fact to .ontology/added.yaml. Review and commit it.\n"), "{shown}");
    assert!(std::fs::read_to_string(&added).unwrap().contains("attributed_to: Ada"));
    assert!(run(&[&one[..], &["--yes"]].concat()).1.contains("already says all of this"));

    // A mistake is named by its line, and stops the whole file.
    let file = root.join("facts.csv");
    let path = file.to_str().unwrap();
    std::fs::write(&file, "thing,says,value,kind\nRefund policy,owned by,Finance,\n\nOrder,,x,Thing\n").unwrap();
    let before = std::fs::read_to_string(&added).unwrap();
    let (ok, _, error) = run(&["add", "--file", path, "--by", "Ada", "--yes"]);
    assert!(!ok && error.contains("problem: line 4 ") && error.contains("nothing was added: 1 row to fix"), "{error}");
    assert_eq!(std::fs::read_to_string(&added).unwrap(), before);

    // 100 facts, two new types and three new predicates (#53).
    let rows: String = (0..100).map(|n| format!("Item {n},{},value {n},{}\n", ["unit", "sent on", "read by"][n % 3], ["Metric", "Report"][n % 2])).collect();
    std::fs::write(&file, rows).unwrap();
    assert!(run(&["add", "--file", path, "--by", "Ada", "--yes"]).1.contains("Added 100 facts"));
    assert!(run(&["search", "Item 98"]).1.contains("metric:item-98"));
    assert!(run(&["context"]).1.contains("value 98"));
    let wiki = root.join("wiki");
    assert!(run(&["wiki", "build", wiki.to_str().unwrap()]).0);
    assert!(std::fs::read_to_string(wiki.join("metric/metric-item-98.md")).unwrap().contains("value 98"));
}

#[test]
fn an_export_is_a_whole_document_with_warnings_apart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(teialo(root, &["init"]).status.success());
    let pack = "entities:\n  - { id: concept:order, label: Order }\nclaims:\n  - { subject: concept:order, predicate: rule, object: { literal: Hush }, qualifiers: { 'onto:scope': field:x } }\n";
    std::fs::write(root.join(".ontology/concepts.yaml"), pack).unwrap();
    assert!(teialo(root, &["sync"]).status.success());
    let piped = teialo(root, &["export"]);
    serde_json::from_slice::<serde_json::Value>(&piped.stdout).unwrap();
    assert!(String::from_utf8(piped.stderr).unwrap().starts_with("warning: left out 1 fact:"));

    let file = root.join("ontology.jsonld");
    let args = ["export", "--out", file.to_str().unwrap()];
    let said = String::from_utf8(teialo(root, &args).stdout).unwrap();
    assert!(said.starts_with("exported repo                  1\nWrote 1 fact to ") && said.contains("[export]"), "{said}");
    assert_eq!(std::fs::read(&file).unwrap(), piped.stdout);
    // One that fails leaves the file that was there.
    assert!(!teialo(root, &[&args[..], &["--source", "nope"]].concat()).status.success());
    assert_eq!(std::fs::read(&file).unwrap(), piped.stdout);
    // The team's address replaces the private one; one that cannot be used is named.
    let config = std::fs::read_to_string(root.join("teialo.toml")).unwrap();
    std::fs::write(root.join("teialo.toml"), format!("{config}\n[export]\nbase = \"https://data.example.com/o/\"\n")).unwrap();
    assert!(!String::from_utf8(teialo(root, &args).stdout).unwrap().contains("[export]"));
    assert!(std::fs::read_to_string(&file).unwrap().contains("https://data.example.com/o/"));
    std::fs::write(root.join("teialo.toml"), format!("{config}\n[export]\nbase = \"ontology\"\n")).unwrap();
    assert!(String::from_utf8(teialo(root, &args).stderr).unwrap().contains("the export's base is `ontology`"));
}

#[test]
fn everything_goes_out_and_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let (root, back) = (dir.path().join("team"), dir.path().join("back"));
    let folder = dir.path().join("out");
    let out = folder.to_str().unwrap();
    std::fs::create_dir(&root).unwrap();
    assert!(teialo(&root, &["init"]).status.success());
    let pack = "entities: [{ id: concept:order, label: Order, definition: What a buyer asks for. }]\nclaims:\n  - { subject: concept:order, predicate: rule, object: { literal: Hush }, qualifiers: { 'onto:scope': field:x } }\n";
    std::fs::write(root.join(".ontology/concepts.yaml"), pack).unwrap();
    assert!(teialo(&root, &["sync"]).status.success());
    let said = |root: &Path, args: &[&str]| {
        let out = teialo(root, args);
        (out.status.success(), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    };

    // It lists first, and nobody can be asked here.
    let (ok, listed, err) = said(&root, &["export", "--all", "--out", out]);
    assert!(
        !ok && listed.contains("graph.jsonld") && err.contains("leaves out 1 restricted fact: concept:order rule") && err.contains("nothing was written"),
        "{listed}{err}"
    );
    assert!(!folder.exists());
    assert!(!said(&root, &["export", "--all"]).0, "it needs a folder");
    assert!(!said(&root, &["export", "--include-restricted"]).0);
    assert!(said(&root, &["export", "--all", "--out", out, "--yes"]).0);
    assert!(!std::fs::read_to_string(folder.join("graph.jsonld")).unwrap().contains("Hush"));
    let (ok, _, err) = said(&root, &["export", "--all", "--out", out, "--yes"]);
    assert!(!ok && err.contains("is not empty"), "{err}");

    let (ok, told, err) = said(&back, &["restore", out]);
    assert!(ok && told.contains("restored repo") && told.contains("Restored 2 facts"), "{told}{err}");
    let shown = said(&back, &["show", "concept:order"]).1;
    assert!(shown.contains("What a buyer asks for.") && !shown.contains("Hush"), "{shown}");
    let (ok, _, err) = said(&back, &["restore", out]);
    assert!(!ok && err.contains("restore into an empty folder"), "{err}");
}
