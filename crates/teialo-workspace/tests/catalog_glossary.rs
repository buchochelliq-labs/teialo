//! `packs/catalog-glossary` (#64): a team's own glossary and catalog, alone or
//! beside the data-modelling pack, whose words for a term, a table and a
//! column it shares.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use teialo_core::{Layer, vocab};
use teialo_workspace::graph::{EntityRequest, ExportRequest, Graph, NewFact, OverviewRequest, SearchRequest};
use teialo_workspace::pack::PackSource;
use teialo_workspace::{SyncOutcome, Workspace};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn pack(name: &str) -> PackSource {
    PackSource::new(name, Layer::Central, repository().join("packs").join(name))
}

/// The fixture's glossary and catalog, with these central packs.
fn team(packs: &[&str]) -> Graph {
    let team = PackSource::new("team", Layer::Repository, repository().join("fixtures/catalog/.ontology"));
    let builder = packs.iter().fold(Graph::builder(), |b, name| b.source(pack(name)));
    let graph = builder.source(team).at("2026-01-01T00:00:00Z").build().unwrap();
    for report in graph.sync(&Default::default()).unwrap() {
        assert!(matches!(report.outcome, SyncOutcome::Synced { .. }), "{report:?}");
    }
    graph
}

/// Without priorities, so that nothing hides a difference.
#[test]
fn what_both_packs_declare_they_declare_alike() {
    let graph = team(&["data-modelling", "catalog-glossary"]);
    let ids = |name: &str| -> BTreeSet<String> { pack(name).load().unwrap().0.into_iter().map(|r| r.claim.subject).collect() };
    let shared: Vec<String> = ids("data-modelling").intersection(&ids("catalog-glossary")).cloned().collect();
    assert!(shared.len() > 10 && shared.contains(&"BusinessConcept".to_string()), "{shared:?}");
    graph
        .read(|ws, store| {
            let schema = ws.schema(store)?;
            for id in &shared {
                let view = ws.resolver(None).resolve_entity(id, &store.records_about(id)?, &schema);
                for p in view.properties.iter().filter(|p| p.predicate != vocab::ALIAS) {
                    assert!(p.conflict.is_none(), "{id} {}", p.predicate);
                    assert!(p.values.iter().all(|v| v.sources.len() == 2), "{id} {}: only one pack says {:?}", p.predicate, p.values);
                }
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn a_glossary_and_catalog_answer_with_or_without_data_models() {
    for packs in [&["catalog-glossary"][..], &["data-modelling", "catalog-glossary"]] {
        let graph = team(packs);
        // A word teams use differently works with no more setup (#54).
        let customer = graph.entity(EntityRequest { id: "concept:customer".into(), ..Default::default() }).unwrap();
        let word = &customer.meanings[0];
        assert_eq!((word.chosen.as_deref(), word.meanings.len()), (None, 2), "{word:?}");
        assert!(word.meanings.iter().any(|m| m.contains("(counted by table:accounts)")), "{word:?}");
        // One list of terms, each with what stands for it.
        let overview = serde_json::to_string(&graph.overview(OverviewRequest::default()).unwrap()).unwrap();
        assert!(overview.contains("concept:net-revenue") && overview.contains("table:orders#net_amount"), "{overview}");
        // A term that is out of use says so where it is found.
        let hits = graph.search(SearchRequest { query: "turnover".into(), ..Default::default() }).unwrap();
        assert!(serde_json::to_string(&hits).unwrap().contains("term_status: deprecated"), "{hits:?}");
    }
}

#[test]
fn the_export_says_it_in_standard_terms() {
    let mut out = Vec::new();
    team(&["catalog-glossary"]).export_jsonld(&ExportRequest { sources: Some(vec!["team".into()]), base: None }, &mut out).unwrap();
    let document: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let nodes = document["@graph"][0]["@graph"].as_array().unwrap();
    let says = |id: &str, expected: &str| {
        let node = nodes.iter().find(|n| n["@id"] == format!("id:{id}")).unwrap_or_else(|| panic!("no {id}"));
        assert!(node.to_string().contains(expected), "{expected} in {node}");
    };
    for (id, terms) in [
        ("glossary:sales", &["skos:ConceptScheme"][..]),
        ("concept:net-revenue", &["skos:Concept\"", "skos:prefLabel", "skos:definition", "skos:broader", "skos:inScheme"]),
        ("concept:turnover", &["dcterms:isReplacedBy"]),
        ("catalog:company", &["dcat:Catalog"]),
        ("dataset:sales", &["dcat:Dataset", "dcat:theme", "dcat:inCatalog", "dcat:Distribution"]),
        ("table:orders", &["dcat:Dataset", "dcterms:isPartOf"]),
    ] {
        terms.iter().for_each(|term| says(id, term));
    }
}

/// A person writes a glossary and a catalog in plain words, as `teialo add`
/// and the app both take them, and nothing new has to be invented.
#[test]
fn a_person_adds_terms_and_tables_in_their_own_words() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".ontology")).unwrap();
    let vocabulary = repository().join("packs/catalog-glossary");
    let config = format!(
        "[[source]]\nid = \"vocabulary\"\nlayer = \"central\"\nkind = \"pack\"\npath = {vocabulary:?}\n\n[[source]]\nid = \"repo\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \".ontology\"\n"
    );
    std::fs::write(dir.path().join("teialo.toml"), config).unwrap();
    let graph = Graph::open(Workspace::load(dir.path()).unwrap()).unwrap();
    graph.sync(&Default::default()).unwrap();
    let rows: Vec<NewFact> = [
        ("Sales words", "glossary", "owner", "Finance", "owned_by"),
        ("Revenue", "term", "means", "Money earned from paid orders.", vocab::DEFINITION),
        ("Revenue", "", "in glossary", "Sales words", "in_glossary"),
        ("Net revenue", "Term", "broader term", "Revenue", "refines"),
        ("Net revenue", "", "also called", "Net sales", vocab::ALIAS),
        ("Net revenue", "", "term status", "approved", "term_status"),
        ("Company data", "catalog", "owned by", "Data team", "owned_by"),
        ("Sales", "dataset", "in catalog", "Company data", "in_catalog"),
        ("Sales", "", "available at", "https://data.example.com/sales", "available_at"),
        ("orders", "table", "in dataset", "Sales", "in_dataset"),
        ("orders", "", "has column", "table:orders#net", "has_column"),
        ("table:orders#net", "column", "stands for", "Net revenue", "represents"),
    ]
    .map(|(thing, kind, says, value, _)| NewFact { thing: thing.into(), kind: Some(kind.into()), says: says.into(), value: value.into() })
    .into();
    let expected = [
        "owned_by",
        vocab::DEFINITION,
        "in_glossary",
        "refines",
        vocab::ALIAS,
        "term_status",
        "owned_by",
        "in_catalog",
        "available_at",
        "in_dataset",
        "has_column",
        "represents",
    ];
    let plan = graph.add_facts(&rows, "Ada").unwrap();
    assert_eq!(plan.facts.iter().map(|f| f.predicate.as_str()).collect::<Vec<_>>(), expected);
    assert!(plan.facts.iter().all(|f| !f.new_predicate && !f.new_kind), "{:?}", plan.facts);
    let net = graph.entity(EntityRequest { id: "term:net-revenue".into(), ..Default::default() }).unwrap();
    assert!(serde_json::to_string(&net).unwrap().contains("term:revenue"), "{net:?}");
}

/// The pack is a vocabulary: adopting it adds no term, table or fact.
#[test]
fn the_pack_brings_no_facts_of_its_own() {
    let (records, _) = pack("catalog-glossary").load().unwrap();
    for r in records.iter().filter(|r| r.claim.predicate == vocab::TYPE) {
        assert!([vocab::TYPE_TYPE, vocab::PREDICATE_TYPE].contains(&r.claim.object.entity().unwrap()), "{r:?}");
    }
    let mut reserved = records.iter().map(|r| r.claim.predicate.as_str());
    assert!(reserved.all(|p| p.starts_with("onto:")));
}
