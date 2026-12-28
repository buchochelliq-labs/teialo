//! Data contracts in and out as ODCS (#67).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use teialo_core::{Authority, Object, vocab};
use teialo_store::MemoryStore;
use teialo_workspace::graph::{ExportRequest, Graph, OdcsReport};
use teialo_workspace::{SyncOutcome, Workspace};

const BASE: &str = "https://data.example.com/ontology/";
/// What another source, such as dbt, says of a table.
const DBT: &str = r##"
entities:
  - id: model.shop.orders
    type: DataAsset
    label: orders
    properties:
      asset_kind: table
      relation: '"warehouse"."main"."orders"'
    relations:
      - { predicate: has_column, target: "model.shop.orders#ORDER_ID" }
      - { predicate: has_column, target: "model.shop.orders#AMOUNT" }
      - { predicate: has_column, target: "model.shop.orders#BUYER" }
  - { id: "model.shop.orders#ORDER_ID", type: Attribute, label: ORDER_ID, properties: { data_type: VARCHAR } }
  - { id: "model.shop.orders#AMOUNT", type: Attribute, label: AMOUNT, properties: { data_type: DOUBLE } }
  - { id: "model.shop.orders#BUYER", type: Attribute, label: BUYER, properties: { data_type: BIGINT } }
claims:
  - { subject: model.shop.orders, predicate: primary_key, object: { literal: [ORDER_ID] }, qualifiers: { basis: tested } }
"##;
const ORDERS: &str = r##"
apiVersion: v3.2.0
kind: DataContract
id: orders
version: 2.0.0
status: active
servers: [{ server: live, type: duckdb, database: warehouse, schema: main }]
team: { name: Order systems }
schema:
  - name: Orders
    physicalName: orders
    physicalType: table
    description: One row per order.
    properties:
      - { name: order_id, logicalType: string, physicalType: character varying(36), primaryKey: true, required: true }
      - name: amount
        logicalType: number
        physicalType: DECIMAL(10,2)
        authoritativeDefinitions:
          - { type: businessDefinition, url: https://data.example.com/ontology/concept:net-revenue }
          - { type: businessDefinition, url: https://data.example.com/ontology/concept:net-revenues }
      - { name: buyer, logicalType: integer }
"##;

type Facts = BTreeSet<(String, String, String)>;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

struct Team {
    dir: tempfile::TempDir,
    store: MemoryStore,
}

impl Team {
    /// A team with a glossary and catalog, contracts, and what `dbt` says.
    fn new(packs: &[&str], contracts: &[(&str, &str)], dbt: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        // The contracts come first here, and still are read last.
        let mut config = format!(
            "[team]\nname = \"Sales\"\n\n[export]\nbase = \"{BASE}\"\n\n[[source]]\nid = \"contracts\"\nlayer = \"repository\"\nkind = \"odcs\"\npath = \"contracts\"\n"
        );
        let mut pack = |id: &str, layer: &str, path: PathBuf| {
            config += &format!("\n[[source]]\nid = \"{id}\"\nlayer = \"{layer}\"\nkind = \"pack\"\npath = \"{}\"\n", path.display());
        };
        packs.iter().for_each(|name| pack(name, "central", repository().join("packs").join(name)));
        pack("team", "repository", repository().join("fixtures/catalog/.ontology"));
        pack("dbt", "repository", dir.path().join("dbt"));
        std::fs::create_dir_all(dir.path().join("dbt")).unwrap();
        std::fs::create_dir_all(dir.path().join("contracts/more")).unwrap();
        std::fs::write(dir.path().join("dbt/models.yaml"), dbt).unwrap();
        std::fs::write(dir.path().join("teialo.toml"), config).unwrap();
        let team = Self { dir, store: MemoryStore::new() };
        contracts.iter().for_each(|(name, text)| team.write(name, text));
        team
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join("contracts").join(name), text).unwrap();
    }

    /// The graph after a sync, and how the contracts went.
    fn sync(&self) -> (Graph, SyncOutcome) {
        let store = self.store.clone();
        let workspace = Workspace::load(self.dir.path()).unwrap().with_store_opener(move || Ok(Box::new(store.clone())));
        let graph = Graph::open(workspace).unwrap();
        let mut contracts = None;
        for report in graph.sync(&Default::default()).unwrap() {
            if report.source_id == "contracts" {
                contracts = Some(report.outcome);
            } else {
                assert!(matches!(report.outcome, SyncOutcome::Synced { .. }), "{report:?}");
            }
        }
        (graph, contracts.unwrap())
    }

    fn read(&self) -> (Graph, String) {
        let (graph, outcome) = self.sync();
        let SyncOutcome::Synced { notes, .. } = outcome else { panic!("{outcome:?}") };
        (graph, notes.join("\n"))
    }
}

/// Every fact the contracts state: subject, predicate, value and qualifiers.
fn facts(graph: &Graph) -> Facts {
    let read = |_: &Workspace, store: &dyn teialo_store::Store| {
        let mut out = BTreeSet::new();
        for id in store.subjects()? {
            for r in store.records_about(&id)?.into_iter().filter(|r| r.provenance.source_id == "contracts") {
                assert_eq!(r.provenance.authority, Authority::Declared);
                assert!(r.provenance.locator.is_some_and(|l| l.contains(".odcs.yaml#")));
                let mut value = match r.claim.object {
                    Object::Entity(to) => format!("-> {to}"),
                    Object::Literal(value) => value.to_string(),
                };
                if !r.claim.qualifiers.is_empty() {
                    value += &format!(" {}", serde_json::to_string(&r.claim.qualifiers).unwrap());
                }
                out.insert((id.clone(), r.claim.predicate, value));
            }
        }
        Ok(out)
    };
    graph.read(read).unwrap()
}

fn says(facts: &Facts, id: &str, predicate: &str) -> Vec<String> {
    facts.iter().filter(|(s, p, _)| s == id && p == predicate).map(|(.., v)| v.clone()).collect()
}

fn export(graph: &Graph, about: &[&str]) -> (String, OdcsReport) {
    let mut out = Vec::new();
    let about: Vec<String> = about.iter().map(|a| a.to_string()).collect();
    let report = graph.export_odcs(&ExportRequest::default(), &about, &mut out).unwrap();
    (String::from_utf8(out).unwrap(), report)
}

#[test]
fn the_standards_own_examples_are_read() {
    let full = include_str!("fixtures/odcs/full-example.odcs.yaml");
    let related = include_str!("fixtures/odcs/relationships.odcs.yaml");
    for packs in [&["catalog-glossary"][..], &["data-modelling"], &["data-modelling", "catalog-glossary"]] {
        let (graph, notes) = Team::new(packs, &[("full.odcs.yaml", full), ("more/related.odcs.yaml", related)], "entities: []").read();
        let facts = facts(&graph);
        let table = "table:53581432-6c55-4ba2-a65f-72344a91553a.tbl";
        assert_eq!(says(&facts, table, "relation"), ["\"pypl-edw.pp_access_views.tbl_1\""]);
        assert_eq!(says(&facts, table, "grain"), ["\"Aggregation on columns txn_ref_dt, pmt_txn_id\""]);
        assert_eq!(says(&facts, table, vocab::ALIAS), ["\"Core Payment Metrics\""]);
        let day = format!("{table}#txn_ref_dt");
        assert_eq!(says(&facts, &day, "data_type"), ["\"date\""]);
        assert_eq!(says(&facts, &day, vocab::ALIAS), ["\"transaction reference date\"", "\"transaction_reference_date\""]);

        let shop = "table:5e9f1c2a-7b6d-4e3f-8a1b-2c3d4e5f6a7b";
        assert_eq!(says(&facts, &format!("{shop}.addresses"), "primary_key"), ["[\"customer_id\",\"address_seq\"] {\"basis\":\"declared\"}"]);
        assert_eq!(
            says(&facts, &format!("{shop}.orders"), "references"),
            [format!(
                "-> {shop}.customers {{\"basis\":\"declared\",\"cardinality\":\"many-to-one\",\"from_columns\":[\"customer_id\"],\"to_columns\":[\"id\"]}}"
            )]
        );
        // What it links to is not in the example itself, and nothing is lost unsaid.
        assert!(notes.contains("columns that the contracts do not have: addresses.address_street, receiver_types.type_code."), "{notes}");
        assert!(notes.contains("links to definitions that no source here has: https://catalog.data.gov/dataset/air-quality"), "{notes}");
        for field in ["quality", "slaProperties", "classification", "roles", "price", "required"] {
            assert!(notes.contains(&format!("{field} ")), "{field} in {notes}");
        }
    }
}

#[test]
fn a_contract_that_disagrees_with_dbt_is_a_conflict() {
    let team = Team::new(&["catalog-glossary"], &[("orders.odcs.yaml", ORDERS)], DBT);
    let (graph, notes) = team.read();
    let conflicts = |id: &str| -> Vec<String> {
        let view = graph.view(id, None).unwrap().unwrap();
        view.properties.iter().filter(|p| p.conflict.is_some()).map(|p| p.predicate.clone()).collect()
    };
    // The one difference, on the table and columns dbt has: not the capitals,
    // the other word for a type, or how each knows the key.
    assert_eq!(conflicts("model.shop.orders#AMOUNT"), ["data_type"]);
    for id in ["model.shop.orders", "model.shop.orders#ORDER_ID", "model.shop.orders#BUYER"] {
        assert_eq!(conflicts(id), [] as [&str; 0], "{id}");
    }
    let facts = facts(&graph);
    assert!(facts.iter().all(|(id, ..)| id.starts_with("model.shop.orders")), "{facts:?}");
    assert_eq!(says(&facts, "model.shop.orders", "owned_by"), ["\"Order systems\""]);
    // Only a link to a term that is here, exactly.
    assert_eq!(says(&facts, "model.shop.orders#AMOUNT", "represents"), ["-> concept:net-revenue"]);
    assert!(notes.contains("no source here has: https://data.example.com/ontology/concept:net-revenues"), "{notes}");
    assert!(notes.contains("required 1"), "{notes}");

    // A key and a type family that differ are conflicts too.
    team.write("orders.odcs.yaml", &ORDERS.replace("primaryKey: true, ", "").replace("logicalType: integer }", "logicalType: string, primaryKey: true }"));
    let (graph, _) = team.read();
    let conflicts =
        |id: &str| graph.view(id, None).unwrap().unwrap().properties.iter().filter(|p| p.conflict.is_some()).map(|p| p.predicate.clone()).collect::<Vec<_>>();
    assert_eq!(conflicts("model.shop.orders"), ["primary_key"]);
    assert_eq!(conflicts("model.shop.orders#BUYER"), ["data_type"]);
}

#[test]
fn a_table_is_tied_by_its_full_name_or_the_id_the_contract_gives() {
    let subject = |contract: &str, dbt: &str| {
        let (graph, notes) = Team::new(&["catalog-glossary"], &[("orders.odcs.yaml", contract)], dbt).read();
        let facts = facts(&graph);
        let (id, ..) = facts.iter().find(|(_, p, v)| p == vocab::TYPE && v == "-> DataAsset").unwrap();
        (id.clone(), notes)
    };
    // One name for two tables, or a name without a schema, ties nothing.
    let (tables, claims) = DBT.split_once("claims:").unwrap();
    let copy = tables.replace("entities:\n", "").replace("model.shop", "model.copy");
    let twice = format!("{tables}{copy}claims:{claims}");
    let elsewhere = ORDERS.replace("schema: main", "schema: test");
    for (contract, dbt) in [(ORDERS, &*twice), (&elsewhere, DBT), (&ORDERS.replace("servers:", "tags:"), DBT)] {
        let (id, notes) = subject(contract, dbt);
        assert_eq!(id, "table:orders.Orders");
        assert!(notes.contains("`teialoId`"), "{notes}");
    }
    let stated = elsewhere.replace("    physicalName: orders\n", "    customProperties: [{ property: teialoId, value: model.shop.orders }]\n");
    assert_eq!(subject(&stated, DBT).0, "model.shop.orders");
}

#[test]
fn other_versions_are_refused_and_drafts_are_no_facts() {
    let team = Team::new(&["catalog-glossary"], &[("orders.odcs.yaml", ORDERS)], DBT);
    let before = facts(&team.read().0);
    for (contract, expected) in [
        (ORDERS.replace("v3.2.0", "v2.2.2"), "contracts/orders.odcs.yaml: it is in ODCS `v2.2.2`, and only version 3 can be read"),
        (ORDERS.replace("v3.2.0", "v4.0.0"), "in ODCS `v4.0.0`"),
        (ORDERS.replace("apiVersion: v3.2.0", ""), "does not say which version of ODCS"),
        (ORDERS.replace("DataContract", "DataProduct"), "`kind` is not `DataContract`"),
        ("a: [".to_string(), "not the YAML it should be"),
    ] {
        team.write("orders.odcs.yaml", &contract);
        let (graph, outcome) = team.sync();
        let SyncOutcome::Failed { error, .. } = outcome else { panic!("{outcome:?}") };
        assert!(error.contains(expected), "{error}");
        // What it said before stays until it can be read again.
        assert_eq!(facts(&graph), before);
    }
    for status in ["draft", "proposed", "retired"] {
        team.write("orders.odcs.yaml", &ORDERS.replace("active", status));
        let (graph, notes) = team.read();
        assert_eq!(facts(&graph), Facts::new());
        assert!(notes.contains(&format!("not in force: contracts/orders.odcs.yaml ({status})")), "{notes}");
    }
    team.write("orders.odcs.yaml", &ORDERS.replace("v3.2.0", "v3.9.0"));
    assert!(team.read().1.contains("newer version of ODCS than 3.2"));

    let empty = Team::new(&["catalog-glossary"], &[], DBT).sync().1;
    assert!(matches!(&empty, SyncOutcome::Failed { error, .. } if error.contains("no data contract in contracts")), "{empty:?}");
    let wordless = Team::new(&["software-architecture"], &[("orders.odcs.yaml", ORDERS)], "entities: []").sync().1;
    assert!(matches!(&wordless, SyncOutcome::Failed { error, .. } if error.contains("no pack here says what a table is")), "{wordless:?}");
}

#[test]
fn references_reach_other_contracts_and_columns_inside_columns() {
    let customers = r##"
apiVersion: v3.1.0
kind: DataContract
id: crm
version: 1.0.0
status: active
schema:
  - id: people
    name: customers
    properties:
      - id: key
        name: id
        logicalType: string
      - id: home
        name: address
        logicalType: object
        properties: [{ id: code, name: postcode, physicalType: "${TYPE:-char(8)}", description: "in ${COUNTRY}" }]
"##;
    let orders = r##"
apiVersion: v3.0.2
kind: DataContract
id: sales
version: 1.0.0
status: active
team:
  - { username: ada, role: Owner, dateOut: "2025-01-01" }
  - { username: grace, name: Grace, role: owner }
schema:
  - name: shop.orders
    properties:
      - name: buyer
        unique: true
        relationships: [{ to: "../crm.odcs.yaml#/schema/people/properties/key" }]
      - name: sent_to
        relationships: [{ to: "../crm.odcs.yaml#schema/people/properties/home/properties/code" }, { to: shop.orders.buyer }]
"##;
    let (graph, notes) = Team::new(&["catalog-glossary"], &[("crm.odcs.yaml", customers), ("more/sales.odcs.yaml", orders)], "entities: []").read();
    let facts = facts(&graph);
    let to = |table: &str, from: &str, to: &str| format!("-> {table} {{\"basis\":\"declared\",\"from_columns\":[\"{from}\"],\"to_columns\":[\"{to}\"]}}");
    assert_eq!(
        says(&facts, "table:sales.shop.orders", "references"),
        [to("table:crm.customers", "buyer", "id"), to("table:crm.customers", "sent_to", "address.postcode"), to("table:sales.shop.orders", "sent_to", "buyer")]
    );
    assert_eq!(says(&facts, "table:sales.shop.orders", "unique_key"), ["[\"buyer\"] {\"basis\":\"declared\"}"]);
    assert_eq!(says(&facts, "table:sales.shop.orders", "owned_by"), ["\"Grace\""]);
    assert_eq!(says(&facts, "table:crm.customers#address.postcode", "data_type"), ["\"char(8)\""]);
    assert_eq!(says(&facts, "table:crm.customers#address.postcode", vocab::DEFINITION), [] as [&str; 0]);
    assert!(notes.contains("a variable that has no default: COUNTRY"), "{notes}");
}

#[test]
fn a_start_on_a_contract_says_what_is_missing() {
    let (graph, _) = Team::new(&["catalog-glossary"], &[("orders.odcs.yaml", ORDERS)], DBT).read();
    let (text, report) = export(&graph, &["Sales"]);
    let contract: serde_json::Value = serde_norway::from_str(&text).unwrap();
    assert_eq!((contract["apiVersion"].as_str(), contract["status"].as_str(), contract["name"].as_str()), (Some("v3.2.0"), Some("draft"), Some("Sales")));
    assert_eq!(contract["id"], format!("{BASE}dataset:sales"));
    assert_eq!(contract["description"]["purpose"], "Every order and who placed it.");
    assert_eq!((report.tables, report.columns, report.terms), (2, 2, 2));
    // Two owners are no one team to name.
    assert!(contract.get("team").is_none() && report.to_finish[0].contains("team"), "{report:?}");
    assert_eq!(report.not_described.get("counts"), Some(&1));
    assert!(text.starts_with("# A start on a data contract in ODCS 3.2.0, from what Teialo knows. It is not finished."), "{text}");
    let net = &contract["schema"][1]["properties"][0];
    assert_eq!((net["name"].as_str(), net["logicalType"].as_str(), net["physicalType"].as_str()), (Some("net_amount"), Some("number"), Some("decimal")));
    assert_eq!(net["authoritativeDefinitions"][0]["url"], format!("{BASE}concept:net-revenue"));

    // Where sources disagree, neither side is written.
    let (text, report) = export(&graph, &["model.shop.orders"]);
    assert_eq!(report.conflicts.iter().map(|c| c.predicate.as_str()).collect::<Vec<_>>(), ["data_type"]);
    assert!(!text.contains("DOUBLE") && !text.contains("DECIMAL"), "{text}");
    assert!(text.contains("name: Order systems"), "{text}");

    // One table's team is not said of another that has none.
    let ownerless = DBT.replace("entities:", "entities:\n  - { id: model.shop.carts, type: DataAsset, label: carts }");
    let (graph, _) = Team::new(&["catalog-glossary"], &[("orders.odcs.yaml", ORDERS)], &ownerless).read();
    let (text, report) = export(&graph, &["model.shop.orders", "carts"]);
    assert!(!text.contains("Order systems") && report.not_described.get("owned_by") == Some(&1), "{text}");

    let unknown = format!("{DBT}  - {{ subject: model.shop.orders, predicate: unique_key, object: {{ literal: [LINE] }} }}\n");
    let (_, report) = export(&Team::new(&["catalog-glossary"], &[("orders.odcs.yaml", ORDERS)], &unknown).read().0, &["model.shop.orders"]);
    assert_eq!(report.not_described.get("unique_key"), Some(&1));
    // Part of a key is another, stronger key, so it is all or nothing.
    let partly = DBT.replace("[ORDER_ID] }", "[ORDER_ID, LINE] }");
    let (text, report) =
        export(&Team::new(&["catalog-glossary"], &[("orders.odcs.yaml", &ORDERS.replace("primaryKey: true, ", ""))], &partly).read().0, &["model.shop.orders"]);
    assert!(!text.contains("primaryKey") && report.not_described.get("primary_key") == Some(&1), "{text}");

    let mut out = Vec::new();
    let unknown = graph.export_odcs(&ExportRequest::default(), &["Nothing".into()], &mut out).unwrap_err().to_string();
    assert!(unknown.contains("`Nothing` is no table here"), "{unknown}");
    // Three things here are called orders or Orders: a person says which.
    let unclear = graph.export_odcs(&ExportRequest::default(), &["orders".into()], &mut out).unwrap_err().to_string();
    assert!(unclear.contains("`model.shop.orders` or `table:orders`"), "{unclear}");
    assert!(out.is_empty());
}

/// What a contract says is still said by the one written from it, once a
/// person puts that in force.
#[test]
fn out_and_in_again_keeps_every_fact() {
    let related = include_str!("fixtures/odcs/relationships.odcs.yaml")
        .replace("addresses.address_street", "addresses.street")
        .replace("name: orders_with", "team: { name: Shop }\nname: orders_with");
    let full = include_str!("fixtures/odcs/full-example.odcs.yaml");
    let team = Team::new(&["catalog-glossary"], &[("related.odcs.yaml", &related), ("full.odcs.yaml", full)], "entities: []");
    let (graph, _) = team.read();
    let before = facts(&graph);
    assert!(before.iter().filter(|(_, p, _)| p == "references").count() > 3, "{before:#?}");
    let (text, _) = export(&graph, &[]);
    assert_eq!(text, export(&graph, &[]).0);
    // The team's own tables are written too; only these are compared.
    let again = Team::new(&["catalog-glossary"], &[("again.odcs.yaml", &text.replace("status: draft", "status: active"))], "entities: []");
    let after = facts(&again.read().0);
    // An owner that not every table has is for a person to settle.
    let without = |facts: &Facts| -> Facts { facts.iter().filter(|(_, p, _)| p != "owned_by").cloned().collect() };
    let lost: Vec<_> = without(&before).difference(&after).cloned().collect();
    assert_eq!(lost, []);
    // Two tables here are called orders, so what leads to a column of one goes by id.
    assert!(text.contains("from: schema/table:5e9f1c2a-7b6d-4e3f-8a1b-2c3d4e5f6a7b-orders/properties/customer_id"), "{text}");
    assert!(text.contains("to: customers.id"), "{text}");
}

/// Ids that differ only in what the standard does not allow in one stay apart.
#[test]
fn a_reference_leads_to_the_table_it_is_about() {
    let table = |id: &str| {
        format!(
            "  - {{ id: {id}, type: DataAsset, label: people, relations: [{{ predicate: has_column, target: \"{id}#a b\" }}, {{ predicate: has_column, target: \"{id}#a.b\" }}] }}\n  - {{ id: \"{id}#a b\", type: Attribute }}\n  - {{ id: \"{id}#a.b\", type: Attribute }}\n"
        )
    };
    let refers = |to: &str, column: &str| {
        format!(
            "  - {{ subject: shop.x, predicate: references, object: {{ entity: {to} }}, qualifiers: {{ from_columns: [a b], to_columns: [{column}], basis: declared }} }}\n"
        )
    };
    let models = format!("entities:\n{}{}claims:\n{}{}", table("shop-x"), table("shop.x"), refers("shop-x", "a.b"), refers("shop.x", "a b"));
    let draft = export(&Team::new(&["catalog-glossary"], &[("orders.odcs.yaml", ORDERS)], &models).read().0, &["shop.x", "shop-x"]).0;
    let again = Team::new(&["catalog-glossary"], &[("again.odcs.yaml", &draft.replace("status: draft", "status: active"))], "entities: []").read().0;
    let to = |table: &str, column: &str| format!("-> {table} {{\"basis\":\"declared\",\"from_columns\":[\"a b\"],\"to_columns\":[\"{column}\"]}}");
    assert_eq!(says(&facts(&again), "shop.x", "references"), [to("shop-x", "a.b"), to("shop.x", "a b")], "{draft}");
}
