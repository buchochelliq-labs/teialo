//! Data catalogs in and out as DCAT (#66).

#![cfg(feature = "dcat")]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use teialo_core::{Object, vocab};
use teialo_store::MemoryStore;
use teialo_workspace::graph::{DcatReport, ExportRequest, Graph};
use teialo_workspace::{SyncOutcome, Workspace};

const CITY: &str = include_str!("fixtures/city.ttl");
const BUDGET: &str = "https://data.city.example/budget";
const CSV: &str = "https://data.city.example/files/budget.csv";
const BASE: &str = "https://data.example.com/ontology/";
const PACKS: &[&str] = &["catalog-glossary"];

type Facts = BTreeSet<(String, String, String)>;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// A team that reads `catalogs`, each an id and a file's text, with these
/// packs; its own facts are the fixture's if `own`.
fn team(catalogs: &[(&str, &str)], packs: &[&str], own: bool) -> (Graph, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let mut config = format!("[team]\nname = \"Sales\"\n\n[export]\nbase = \"{BASE}\"\n");
    for (id, text) in catalogs {
        std::fs::write(dir.path().join(format!("{id}.ttl")), text).unwrap();
        config += &format!("\n[[source]]\nid = \"{id}\"\nlayer = \"central\"\nkind = \"dcat\"\npath = \"{id}.ttl\"\n");
    }
    let mut pack = |id: &str, layer: &str, path: PathBuf| {
        config += &format!("\n[[source]]\nid = \"{id}\"\nlayer = \"{layer}\"\nkind = \"pack\"\npath = \"{}\"\n", path.display());
    };
    packs.iter().for_each(|name| pack(name, "central", repository().join("packs").join(name)));
    if own {
        pack("team", "repository", repository().join("fixtures/catalog/.ontology"));
    }
    std::fs::write(dir.path().join("teialo.toml"), config).unwrap();
    let store = MemoryStore::new();
    let workspace = Workspace::load(dir.path()).unwrap().with_store_opener(move || Ok(Box::new(store.clone())));
    let graph = Graph::open(workspace).unwrap();
    let mut said = Vec::new();
    for report in graph.sync(&Default::default()).unwrap() {
        match report.outcome {
            SyncOutcome::Synced { notes, .. } => said.extend(notes),
            other => panic!("{}: {other:?}", report.source_id),
        }
    }
    (graph, said)
}

/// Every fact of `source`: subject, predicate, and value with its qualifiers.
fn facts(graph: &Graph, source: &str) -> Facts {
    let read = |_: &Workspace, store: &dyn teialo_store::Store| {
        let mut out = BTreeSet::new();
        for id in store.subjects()? {
            for r in store.records_about(&id)?.into_iter().filter(|r| r.provenance.source_id == source) {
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

fn export(graph: &Graph, source: Option<&str>) -> (String, DcatReport) {
    let mut out = Vec::new();
    let report = graph.export_dcat(&ExportRequest { sources: source.map(|s| vec![s.into()]), base: None }, &mut out).unwrap();
    (String::from_utf8(out).unwrap(), report)
}

#[test]
fn a_catalog_is_read_in_the_teams_own_words() {
    let (graph, notes) = team(&[("city", CITY)], PACKS, false);
    let facts = facts(&graph, "city");
    let said = |s: &str, p: &str, v: &str| assert!(facts.contains(&(s.into(), p.into(), v.into())), "{s} {p} {v}\n{facts:#?}");
    let (catalog, transport) = ("https://data.city.example/catalog", "https://data.city.example/transport");
    said(catalog, vocab::TYPE, "-> Catalog");
    said(catalog, vocab::LABEL, "\"City data\"");
    said(catalog, vocab::DEFINITION, "\"All data the city shares.\"");
    said(catalog, "publisher", "-> https://data.city.example/office");
    said("https://data.city.example/office", vocab::LABEL, "\"Open data office\"");
    said(transport, "in_catalog", &format!("-> {catalog}"));
    said(transport, "publisher", "\"Transport department\" {\"type\":\"foaf:Organization\"}");
    // `Dataset` has the standard's own name, so it is not in doubt beside `DataAsset`.
    said(BUDGET, vocab::TYPE, "-> Dataset");
    said(BUDGET, "in_catalog", &format!("-> {catalog}"));
    said(BUDGET, "publisher", "\"Treasury\"");
    said(BUDGET, "keyword", "\"money\"");
    said(BUDGET, "keyword", "\"spending\"");
    said(BUDGET, "theme", "-> https://finance.example.com/terms#revenue");
    said(BUDGET, "available_at", &format!("\"{BUDGET}\""));
    said(
        "https://data.city.example/trips",
        "available_at",
        "\"https://data.city.example/files/trips.parquet\" {\"dcat:downloadURL\":\"https://data.city.example/files/trips.parquet\"}",
    );
    said("https://data.city.example/stops", "in_dataset", "-> https://data.city.example/trips");
    let csv = facts.iter().find(|f| f.0 == BUDGET && f.2.starts_with(&format!("\"{CSV}\""))).unwrap();
    for told in ["\"dcat:byteSize\":5120", "\"dcterms:title\":\"Budget as CSV\"", "\"id\":\"https://data.city.example/budget-csv\"", "media-types/text/csv"] {
        assert!(csv.2.contains(told), "{told}\n{csv:?}");
    }
    assert!(!facts.iter().any(|f| f.0.ends_with("budget-csv")), "{facts:#?}");
    said(BUDGET, "http://www.w3.org/ns/dcat#contactPoint", "\"budget@city.example\" {\"vcard:hasEmail\":\"mailto:budget@city.example\"}");
    // Kept, though no pack has a word for it.
    said("https://data.city.example/api", "http://www.w3.org/ns/dcat#endpointURL", "-> https://api.city.example/v1");

    let notes = notes.join("\n");
    for told in ["2 texts in other languages (de 2)", "dcat:distribution 1, dcterms:temporal 1", "dcat:themeTaxonomy 1"] {
        assert!(notes.contains(told), "{told}\n{notes}");
    }
}

/// With any packs, or none.
#[test]
fn in_out_and_in_again_gives_the_same_facts() {
    for packs in [PACKS, &["data-modelling", "catalog-glossary"], &["data-modelling"], &[]] {
        let (first, _) = team(&[("city", CITY)], packs, false);
        let (text, report) = export(&first, Some("city"));
        assert_eq!((report.catalogs, report.datasets), (2, 3), "{text}");
        assert_eq!((report.own_words.len(), report.conflicts.len(), report.plainer, report.other_terms), (0, 0, 0, 0), "{report:?}");
        let (second, notes) = team(&[("city", &text)], packs, false);
        assert_eq!(facts(&first, "city"), facts(&second, "city"), "{packs:?}\n{text}");
        assert_eq!(text.matches("dcat:CatalogRecord").count(), export(&second, Some("city")).0.matches("dcat:CatalogRecord").count());
        assert!(!notes.iter().any(|n| n.contains("left out")), "{notes:?}");
    }
}

/// A distribution keeps its address under the export's own base too.
#[test]
fn a_distribution_under_the_base_keeps_its_address() {
    let csv = format!("<{BASE}distribution:csv>");
    let city = CITY.replace("city:budget-csv", &csv);
    assert_ne!(city, CITY);
    let (first, _) = team(&[("city", &city)], PACKS, false);
    let (text, _) = export(&first, Some("city"));
    assert!(text.contains(&format!("\n{csv}\n")), "{text}");
    let (second, _) = team(&[("city", &text)], PACKS, false);
    assert_eq!(facts(&first, "city"), facts(&second, "city"), "{text}");
}

/// What DCAT-AP 3.0.1, the profile of the EU's data portals, says a catalog
/// must have, and an export can always give if the facts are there.
fn has_what_portals_ask_for(text: &str) {
    let mut things: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
    for triple in oxttl::TurtleParser::new().for_slice(text) {
        let triple = triple.unwrap();
        let (types, properties) = things.entry(triple.subject.to_string()).or_default();
        properties.insert(triple.predicate.to_string());
        if triple.predicate.as_str().ends_with("#type") {
            types.insert(triple.object.to_string());
        }
    }
    let dcterms = "http://purl.org/dc/terms/";
    let mut checked = BTreeSet::new();
    for (class, needs) in [
        ("http://www.w3.org/ns/dcat#Catalog", vec![format!("{dcterms}title"), format!("{dcterms}description"), format!("{dcterms}publisher")]),
        ("http://www.w3.org/ns/dcat#Dataset", vec![format!("{dcterms}title"), format!("{dcterms}description")]),
        ("http://www.w3.org/ns/dcat#Distribution", vec!["http://www.w3.org/ns/dcat#accessURL".into()]),
        ("http://www.w3.org/ns/dcat#CatalogRecord", vec![format!("{dcterms}modified"), "http://xmlns.com/foaf/0.1/primaryTopic".into()]),
        ("http://xmlns.com/foaf/0.1/Agent", vec!["http://xmlns.com/foaf/0.1/name".into()]),
    ] {
        for (id, (_, properties)) in things.iter().filter(|(_, (types, _))| types.contains(&format!("<{class}>"))) {
            checked.insert(class);
            assert!(needs.iter().all(|need| properties.contains(&format!("<{need}>"))), "{id} {properties:?}");
        }
    }
    assert_eq!(checked.len(), 5);
}

/// The team's own catalog lists its own, and the city's stays one of its own.
#[test]
fn an_outside_catalog_stays_a_catalog_of_its_own() {
    let (graph, _) = team(&[("city", CITY)], PACKS, true);
    let (text, report) = export(&graph, None);
    let node = |name: &str| {
        let start = text.find(&format!("\n{name}\n")).unwrap_or_else(|| panic!("{name}\n{text}"));
        text[start..].split(" .\n").next().unwrap().to_string()
    };
    let whole = node(&format!("<{BASE}export/catalog>"));
    assert!(whole.contains("dcterms:title \"Sales data catalog\"") && !whole.contains("dcat:dataset"), "{whole}");
    assert!(whole.contains(&format!("dcat:catalog <{BASE}catalog:company>, <https://data.city.example/catalog>")), "{whole}");
    let own = node(&format!("<{BASE}catalog:company>"));
    assert!(own.contains(&format!("dcat:dataset <{BASE}dataset:sales>")) && !own.contains("city.example"), "{own}");
    let sales = node(&format!("<{BASE}dataset:sales>"));
    for told in [
        "dcterms:title \"Sales\"",
        "dcat:distribution [ a dcat:Distribution ; dcat:accessURL <https://data.example.com/sales> ]",
        &format!("dcat:theme <{BASE}concept:revenue>"),
    ] {
        assert!(sales.contains(told), "{told}\n{sales}");
    }
    // A table says that it is one, as both are `dcat:Dataset`.
    assert!(node(&format!("<{BASE}table:orders>")).contains(&format!("a dcat:Dataset, <{BASE}DataAsset>")), "{text}");
    // The terms that catalogs use come with them; the rest are for SKOS.
    assert!(node(&format!("<{BASE}concept:revenue>")).contains("skos:prefLabel \"Revenue\"") && report.other_terms > 0, "{report:?}");
    // Who said it, and when.
    let record = node(&format!("<{BASE}export/record/team/dataset:sales>"));
    assert!(record.contains(&format!("prov:wasDerivedFrom <{BASE}source/team>")) && record.contains("^^xsd:dateTime"), "{record}");
    // Columns are for a data contract, and a term that no dataset uses for SKOS.
    assert_eq!(report.not_described.keys().map(String::as_str).collect::<Vec<_>>(), ["has_column", "meaning_of"], "{report:?}");
    assert!(!text.contains("has_column"), "{text}");

    has_what_portals_ask_for(&text);
    // For checks with other tools.
    if let Some(folder) = std::env::var_os("TEIALO_KEEP_EXPORTS") {
        std::fs::write(Path::new(&folder).join("both.ttl"), &text).unwrap();
        std::fs::write(Path::new(&folder).join("city.ttl"), export(&graph, Some("city")).0).unwrap();
    }

    // It comes back as its own.
    let (back, _) = team(&[("city", &text)], PACKS, false);
    let about = |facts: Facts, id: &str| facts.into_iter().filter(|f| f.0 == id && f.1 != "has_column").collect::<Facts>();
    for id in ["dataset:sales", "table:orders", "catalog:company", "concept:revenue"] {
        assert_eq!(about(facts(&back, "city"), id), about(facts(&graph, "team"), id));
    }
}

#[test]
fn two_catalogs_that_disagree_are_a_conflict() {
    let other = CITY.replace("What the city plans to spend.", "What was spent.").replace("\"Treasury\"@en", "\"Audit office\"@en");
    let (graph, _) = team(&[("city", CITY), ("audit", &other)], PACKS, false);
    let (text, report) = export(&graph, None);
    let conflicts: Vec<_> = report.conflicts.iter().map(|c| (c.id.as_str(), c.predicate.as_str(), c.written.is_some(), c.left_out.len())).collect();
    assert_eq!(conflicts, [(BUDGET, vocab::DEFINITION, false, 2), (BUDGET, "publisher", false, 2)]);
    assert!(!text.contains("Treasury") && !text.contains("Audit office"), "{text}");
    // Each is still there to be asked about, and to be exported alone.
    assert!(export(&graph, Some("audit")).0.contains("What was spent."));
    for source in ["city", "audit"] {
        assert!(text.contains(&format!("<{BASE}export/record/{source}/")), "{text}");
    }
}

#[test]
fn services_and_series_are_entries_too() {
    let prefixes = "@prefix dcat: <http://www.w3.org/ns/dcat#> .\n@prefix dct: <http://purl.org/dc/terms/> .\n";
    for (class, link, counted) in [("DataService", "dcat:service", (0, 0, 1)), ("DatasetSeries", "dcat:dataset", (0, 1, 0))] {
        let only = format!("{prefixes}<https://a.example.com/x> a dcat:{class} ; dct:title \"X\" .\n");
        let (graph, _) = team(&[("a", &only)], PACKS, false);
        let (text, report) = export(&graph, None);
        assert_eq!((report.catalogs, report.datasets, report.services), counted, "{text}");
        assert!(text.contains(&format!("{link} <https://a.example.com/x>")), "{text}");
    }
}

#[test]
fn what_is_not_a_catalog_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.ttl"), include_str!("fixtures/finance.ttl")).unwrap();
    std::fs::write(dir.path().join("teialo.toml"), "[[source]]\nid = \"a\"\nlayer = \"central\"\nkind = \"dcat\"\npath = \"a.ttl\"\n").unwrap();
    let store = MemoryStore::new();
    let graph = Graph::open(Workspace::load(dir.path()).unwrap().with_store_opener(move || Ok(Box::new(store.clone())))).unwrap();
    let report = graph.sync(&Default::default()).unwrap().remove(0);
    assert!(matches!(&report.outcome, SyncOutcome::Failed { error, .. } if error.contains("not a data catalog in DCAT")), "{report:?}");
}
