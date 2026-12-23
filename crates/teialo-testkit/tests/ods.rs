//! The ontology complementing OpenDataSuite: ODS supplies structure with evidence,
//! the repository adds meaning, and the agent sees both through one MCP server.
//!
//! The source is examples/opendatasuite/ods_source.py, outside Teialo's crates.
//! Most of this needs the `ods` CLI (`pip install opendatasuite==0.0.2`, or `TEIALO_ODS_BIN`).
//! CI installs it; locally the test skips with a message when it is missing.

#![cfg(feature = "sessions")]

use serde_json::{Value, json};
use teialo_testkit::fixture::{ods_available, repo_root};
use teialo_testkit::{Fixture, Session, invariants};

/// The source: a script, run as a `command`.
fn script() -> std::path::PathBuf {
    repo_root().join("examples/opendatasuite/ods_source.py")
}

fn property<'a>(entity: &'a Value, predicate: &str) -> &'a Value {
    entity["entity"]["properties"].as_array().unwrap().iter().find(|p| p["predicate"] == predicate).unwrap_or_else(|| panic!("no {predicate} in {entity}"))
}

#[tokio::test]
async fn ods_structure_and_repository_meaning_meet() {
    if !ods_available() {
        eprintln!("skipping: OpenDataSuite `ods` not found (pip install opendatasuite==0.0.2, or set TEIALO_ODS_BIN)");
        return;
    }
    let fixture = Fixture::new("jaffle").unwrap();
    let before = fixture.repository_files().unwrap();
    let mut session = Session::start(&fixture).await.unwrap();

    let (_, status) = session.call("ontology_status", json!({})).await.unwrap();
    let dbt = status["sources"].as_array().unwrap().iter().find(|s| s["source_id"] == "dbt").unwrap();
    assert_eq!(dbt["kind"], "command");
    assert!(dbt["record_count"].as_u64().unwrap() > 50);

    // Structure from ODS, with its evidence; meaning from the repository.
    let (_, orders) = session.call("ontology_entity", json!({ "id": "model.jaffle_ods.orders", "detail": "full" })).await.unwrap();
    let pk = &property(&orders, "primary_key")["values"][0];
    assert_eq!(pk["object"], json!({ "literal": ["order_id"] }));
    assert_eq!(pk["qualifiers"]["basis"], "declared");
    assert_eq!(pk["sources"][0]["source_id"], "dbt");
    assert_eq!(pk["sources"][0]["authority"], "declared");
    assert_eq!(property(&orders, "grain")["values"][0]["sources"][0]["source_id"], "repo");
    assert_eq!(property(&orders, "represents")["values"][0]["object"]["entity"], "concept:order");

    // A tested relationship stays `observed`, with the test as evidence.
    let refs = property(&orders, "references")["values"].as_array().unwrap();
    let to_customers = refs.iter().find(|v| v["object"]["entity"] == "model.jaffle_ods.customers").unwrap();
    assert_eq!(to_customers["sources"][0]["authority"], "observed");
    assert!(to_customers["sources"][0]["rationale"].as_str().unwrap().contains("test.jaffle_ods.relationships"));

    // ODS's documented description and the team's definition disagree: priority
    // picks the team's, and ODS's stays visible as a candidate.
    let (_, customers) = session.call("ontology_entity", json!({ "id": "model.jaffle_ods.customers", "detail": "full" })).await.unwrap();
    let definition = property(&customers, "onto:definition");
    assert_eq!(definition["conflict"]["status"], "resolved_by_priority");
    assert_eq!(definition["conflict"]["selected_source"], "repo");
    assert!(definition["conflict"]["candidates"].to_string().contains("One row per customer with order statistics."));

    // From a business concept to the physical structure ODS found.
    let (_, around) = session.call("ontology_context", json!({ "ids": ["concept:order"], "depth": 2, "include": "all", "max_chars": 20000 })).await.unwrap();
    let edges = around["relationships"].to_string();
    assert!(edges.contains("model.jaffle_ods.order_events"), "both assets representing the concept: {around}");
    assert!(edges.contains(" references → "), "ODS key relationships one hop further: {around}");

    // Columns share ODS's ids.
    let (_, column) = session.call("ontology_entity", json!({ "id": "model.jaffle_ods.orders#customer_id", "detail": "full" })).await.unwrap();
    assert_eq!(column["found"], true);
    assert!(property(&column, "data_type")["values"][0]["object"]["literal"].is_string());

    let (_, hits) = session.call("ontology_search", json!({ "query": "customer order rank" })).await.unwrap();
    assert_eq!(hits["hits"][0]["id"], "model.jaffle_ods.customer_order_rank");

    let transcript = session.close().await.unwrap();
    invariants::check(&transcript, &before, &fixture.repository_files().unwrap()).assert_clean();
}

#[test]
fn a_missing_ods_is_reported_and_other_sources_still_sync() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".ontology")).unwrap();
    std::fs::write(dir.path().join(".ontology/a.yaml"), "entities:\n  - { id: concept:x, label: X }\n").unwrap();
    let script = serde_json::to_string(&script()).unwrap();
    std::fs::write(
        dir.path().join("teialo.toml"),
        format!(
            "[[source]]\nid = \"dbt\"\nlayer = \"repository\"\nkind = \"command\"\ncommand = [\"python3\", {script}, \"--ods\", \"definitely-not-ods\"]\n\n\
             [[source]]\nid = \"repo\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \".ontology\"\n"
        ),
    )
    .unwrap();
    let workspace = teialo_workspace::Workspace::load(dir.path()).unwrap();
    workspace.trust("dbt").unwrap();
    let mut store = workspace.open_store().unwrap();
    let reports = workspace.sync(&mut store, &Default::default()).unwrap();
    let failed = serde_json::to_string(&reports[0]).unwrap();
    assert!(failed.contains("failed") && failed.contains("pip install opendatasuite"), "{failed}");
    assert!(serde_json::to_string(&reports[1]).unwrap().contains("synced"));
}

/// Run the script on an `ods` that prints `envelope`: its records, or its error.
fn translate(envelope: &str) -> Result<Vec<Value>, String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("envelope.json"), envelope).unwrap();
    let ods = dir.path().join("ods");
    std::fs::write(&ods, "#!/bin/sh\ncat envelope.json\n").unwrap();
    std::fs::set_permissions(&ods, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = std::process::Command::new("python3").arg(script()).arg("--ods").arg(&ods).current_dir(dir.path()).output().unwrap();
    if !out.status.success() {
        assert!(out.stdout.is_empty(), "nothing is printed when it fails");
        return Err(String::from_utf8(out.stderr).unwrap());
    }
    Ok(String::from_utf8(out.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect())
}

const ENVELOPE: &str = include_str!("data/erd-envelope.json");

#[test]
fn the_script_translates_assets_columns_keys_and_relationships() {
    let lines = translate(ENVELOPE).unwrap();
    assert_eq!(lines[0]["protocol"], 1);
    let records = &lines[1..];
    assert!(records.iter().all(|r| r["source_version"] == "ods 0.0.2"));
    let find = |subject: &str, predicate: &str| -> Vec<&Value> {
        records.iter().filter(|r| r["claim"]["subject"] == subject && r["claim"]["predicate"] == predicate).collect()
    };

    let orders = "model.jaffle_ods.orders";
    assert_eq!(find(orders, "onto:type")[0]["claim"]["object"], json!({ "entity": "DataAsset" }));
    assert!(find(orders, "has_column").iter().any(|r| r["claim"]["object"]["entity"] == "model.jaffle_ods.orders#customer_id"));

    let rank = find("model.jaffle_ods.customer_order_rank", "primary_key")[0];
    assert_eq!(rank["claim"]["object"], json!({ "literal": ["customer_id", "order_seq"] }));
    assert_eq!(rank["authority"], "declared");
    assert!(rank["rationale"].as_str().unwrap().contains("constraint primary_key"));

    let tested = find(orders, "references").into_iter().find(|r| r["claim"]["object"]["entity"] == "model.jaffle_ods.customers").unwrap();
    assert_eq!(tested["authority"], "observed", "a tested relationship is observed, not declared");
    assert_eq!(tested["claim"]["qualifiers"]["basis"], "tested");
    assert_eq!(tested["claim"]["qualifiers"]["cardinality"], "many_to_one");
    assert_eq!(tested["claim"]["qualifiers"]["from_columns"], json!(["customer_id"]));
}

#[test]
fn the_script_never_upgrades_evidence() {
    for (basis, authority) in
        [("declared", "declared"), ("tested", "observed"), ("joined", "observed"), ("inferred", "inferred"), ("from_the_future", "inferred")]
    {
        let mut envelope: Value = serde_json::from_str(ENVELOPE).unwrap();
        for relationship in envelope["result"]["erd"]["relationships"].as_array_mut().unwrap() {
            relationship["basis"] = json!(basis);
        }
        let lines = translate(&envelope.to_string()).unwrap();
        let references: Vec<_> = lines.iter().filter(|r| r["claim"]["predicate"] == "references").collect();
        assert!(!references.is_empty() && references.iter().all(|r| r["authority"] == authority), "{basis}");
    }
}

#[test]
fn the_script_reports_failures_and_unknown_versions() {
    let failed = r#"{"schema_version":{"major":1,"minor":0},"command":"erd","ods_version":"0.0.2","result":null,
        "diagnostics":[{"level":"error","code":"ODS-E0201","message":"no manifest.json","hint":"run `dbt parse`"}]}"#;
    let error = translate(failed).unwrap_err();
    assert!(error.contains("ODS-E0201") && error.contains("dbt parse"), "{error}");
    assert!(translate(&ENVELOPE.replacen("\"major\": 1", "\"major\": 2", 1)).unwrap_err().contains("not supported"));
    assert!(translate("not json").unwrap_err().contains("not an ODS JSON envelope"));
}
