//! Glossaries in and out as SKOS (#65).

#![cfg(feature = "skos")]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use teialo_core::{Layer, Object, vocab};
use teialo_store::MemoryStore;
use teialo_workspace::graph::{EntityRequest, ExportRequest, Graph, SearchRequest, SkosReport};
use teialo_workspace::pack::PackText;
use teialo_workspace::{SyncOutcome, Workspace};

const FINANCE: &str = include_str!("fixtures/finance.ttl");
const REVENUE: &str = "https://finance.example.com/terms#revenue";
const NET: &str = "https://finance.example.com/terms#net-revenue";
const BASE: &str = "https://data.example.com/ontology/";

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// A workspace that reads `file` as SKOS. The source is configured before the
/// packs whose words it uses.
struct Team {
    dir: tempfile::TempDir,
    file: &'static str,
}

impl Team {
    fn new(file: &'static str, text: &str, packs: &[&str], settings: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut config =
            format!("[export]\nbase = \"{BASE}\"\n\n[[source]]\nid = \"finance\"\nlayer = \"central\"\nkind = \"skos\"\npath = \"{file}\"\n{settings}\n");
        for pack in packs {
            let path = repository().join("packs").join(pack);
            config += &format!("\n[[source]]\nid = \"{pack}\"\nlayer = \"central\"\nkind = \"pack\"\npath = \"{}\"\n", path.display());
        }
        std::fs::write(dir.path().join("teialo.toml"), config).unwrap();
        let team = Self { dir, file };
        team.write(text);
        team
    }

    fn write(&self, text: &str) {
        std::fs::write(self.dir.path().join(self.file), text).unwrap();
    }

    fn graph(&self) -> Graph {
        let store = MemoryStore::new();
        let workspace = Workspace::load(self.dir.path()).unwrap().with_store_opener(move || Ok(Box::new(store.clone())));
        Graph::open(workspace).unwrap()
    }

    /// Synced, with the notes of the SKOS source.
    fn synced(&self) -> (Graph, Vec<String>) {
        let graph = self.graph();
        let notes = sync(&graph).unwrap();
        (graph, notes)
    }
}

/// The notes of the SKOS source, or why it failed.
fn sync(graph: &Graph) -> Result<Vec<String>, String> {
    let report = graph.sync(&Default::default()).unwrap().into_iter().find(|r| r.source_id == "finance").unwrap();
    match report.outcome {
        SyncOutcome::Synced { notes, .. } => Ok(notes),
        SyncOutcome::Failed { error, .. } => Err(error),
    }
}

/// Every fact of `source`, as subject, predicate and value.
fn facts(graph: &Graph, source: &str) -> BTreeSet<(String, String, String)> {
    graph
        .read(|_, store| {
            let mut out = BTreeSet::new();
            for id in store.subjects()? {
                for r in store.records_about(&id)?.into_iter().filter(|r| r.provenance.source_id == source) {
                    let value = match r.claim.object {
                        Object::Entity(to) => format!("-> {to}"),
                        Object::Literal(value) => value.to_string(),
                    };
                    out.insert((id.clone(), r.claim.predicate, value));
                }
            }
            Ok(out)
        })
        .unwrap()
}

fn has(facts: &BTreeSet<(String, String, String)>, subject: &str, predicate: &str, value: &str) -> bool {
    facts.contains(&(subject.into(), predicate.into(), value.into()))
}

fn export(graph: &Graph, source: Option<&str>) -> (String, SkosReport) {
    let mut out = Vec::new();
    let report = graph.export_skos(&ExportRequest { sources: source.map(|s| vec![s.into()]), base: None }, &mut out).unwrap();
    (String::from_utf8(out).unwrap(), report)
}

#[test]
fn a_glossary_is_read_in_the_teams_own_words() {
    let (graph, notes) = Team::new("finance.ttl", FINANCE, &["catalog-glossary"], "").synced();
    let facts = facts(&graph, "finance");
    let said = |s: &str, p: &str, v: &str| assert!(has(&facts, s, p, v), "{s} {p} {v}\n{facts:#?}");
    let glossary = "https://finance.example.com/terms#glossary";
    said(REVENUE, vocab::TYPE, "-> BusinessConcept");
    said(REVENUE, vocab::LABEL, "\"Revenue\"");
    said(REVENUE, vocab::ALIAS, "\"Sales\"");
    said(REVENUE, vocab::HIDDEN_ALIAS, "\"Revenu\"");
    said(REVENUE, vocab::DEFINITION, "\"Money earned, before costs.\\nNot cash received.\"");
    said(REVENUE, "code", "\"FIN-001\"");
    said(REVENUE, "same_as", "-> https://other.example.com/id/42");
    said(REVENUE, "top_term_of", &format!("-> {glossary}"));
    said(REVENUE, "in_glossary", &format!("-> {glossary}"));
    said(NET, "http://purl.org/dc/terms/creator", "\"Someone\"");
    said(NET, "refines", &format!("-> {REVENUE}"));
    said(glossary, vocab::TYPE, "-> Glossary");
    said(glossary, vocab::LABEL, "\"Finance glossary\"");
    said(glossary, vocab::DEFINITION, "\"The words finance uses.\"");
    // What no pack has a word for, or several, is kept.
    let turnover = "https://finance.example.com/terms#turnover";
    said(turnover, "replaced_by", &format!("-> {NET}"));
    said(turnover, "http://www.w3.org/2002/07/owl#deprecated", "true");
    said(turnover, "http://purl.org/dc/terms/isPartOf", &format!("-> {glossary}"));
    said("https://finance.example.com/terms#headline", "http://www.w3.org/2004/02/skos/core#member", &format!("-> {NET}"));
    // `narrower` and `broader` said the same thing.
    assert_eq!(facts.iter().filter(|f| f.1 == "refines" || f.1.ends_with("narrower")).count(), 1);

    let notes = notes.join("\n");
    for told in [
        "3 texts in other languages (de 3): this source reads `en`",
        "1 term has no name in `en`",
        "blank nodes): dcterms:source 1",
        // `in_dataset` is a kind of it, but not for a glossary.
        "dcterms:isPartOf 1",
        "skos:member 2",
    ] {
        assert!(notes.contains(told), "{told}\n{notes}");
    }

    // A person finds it as any other term, a misspelling included.
    let hits = graph.search(SearchRequest { query: "revenu".into(), ..Default::default() }).unwrap();
    assert!(hits.hits.iter().any(|h| h.id == REVENUE), "{hits:?}");
    let entity = serde_json::to_string(&graph.entity(EntityRequest { id: REVENUE.into(), ..Default::default() }).unwrap()).unwrap();
    assert!(entity.contains("Money earned") && entity.contains("code: FIN-001"), "{entity}");
}

#[test]
fn in_out_and_in_again_gives_the_same_facts() {
    for packs in [&["catalog-glossary"][..], &["data-modelling"], &[]] {
        let (first, _) = Team::new("finance.ttl", FINANCE, packs, "").synced();
        let (text, report) = export(&first, Some("finance"));
        assert_eq!((report.terms, report.glossaries), (3, 1), "{text}");
        assert!(report.own_words.is_empty() && report.conflicts.is_empty(), "{report:?}");
        let (second, _) = Team::new("finance.ttl", &text, packs, "").synced();
        assert_eq!(facts(&first, "finance"), facts(&second, "finance"), "{packs:?}\n{text}");
        assert_eq!(text, export(&second, Some("finance")).0);
    }
}

/// SKOS lets a term have several of anything but names.
#[test]
fn several_values_are_no_disagreement() {
    let text = format!(
        "{FINANCE}\nfin:revenue skos:changeNote \"Reworded\"@en, \"Added\"@en ; skos:definition \"Income from sales.\"@en ; skos:hiddenLabel \"Revnue\"@en .\n"
    );
    let (first, _) = Team::new("finance.ttl", &text, &["catalog-glossary"], "").synced();
    let (out, report) = export(&first, Some("finance"));
    assert!(report.conflicts.is_empty(), "{report:?}");
    for kept in ["\"Added\", \"Reworded\"", "\"Revenu\"", "\"Revnue\"", "\"Income from sales.\"", "\"Money earned, before costs."] {
        assert!(out.contains(kept), "{kept}\n{out}");
    }
    let (second, _) = Team::new("finance.ttl", &out, &["catalog-glossary"], "").synced();
    assert_eq!(facts(&first, "finance"), facts(&second, "finance"));
}

/// A type is a kind of term only while that holds.
#[test]
fn an_ended_kind_of_makes_no_term() {
    let pack = |valid: &str| {
        let facts = format!(
            "types: [{{ id: Term, maps_to: 'skos:Concept' }}, {{ id: Measure }}]\nentities: [{{ id: churn, type: Measure, label: Churn }}]\nclaims:\n  - {{ subject: Measure, predicate: 'onto:subtype_of', object: {{ entity: Term }}, valid: {{ {valid} }} }}\n"
        );
        PackText::new("a", Layer::Repository).file("facts.yaml", facts)
    };
    for (valid, terms) in [("from: 2020-01-01", 1), ("until: 2020-01-01", 0), ("from: 2030-01-01", 0)] {
        let graph = Graph::builder().source(pack(valid)).at("2026-01-01T00:00:00Z").build().unwrap();
        graph.sync(&Default::default()).unwrap();
        let (text, report) = export(&graph, None);
        assert_eq!((report.terms, text.contains("Churn")), (terms, terms == 1), "{valid}\n{text}");
    }
}

/// The team's own glossary goes out, and comes back under its own ids.
#[test]
fn a_teams_own_glossary_comes_back_as_its_own() {
    let own = Team::new("finance.ttl", FINANCE, &["catalog-glossary"], "");
    let config = own.dir.path().join("teialo.toml");
    let team = repository().join("fixtures/catalog/.ontology");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("{text}\n[[source]]\nid = \"team\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \"{}\"\n", team.display())).unwrap();
    let (graph, _) = own.synced();
    let (text, report) = export(&graph, Some("team"));
    assert!(text.contains(&format!("<{BASE}concept:net-revenue>\n    a skos:Concept ;")), "{text}");
    assert!(text.contains(&format!("skos:broader <{BASE}concept:revenue>")) && !text.contains("table:orders"), "{text}");
    assert_eq!(report.own_words.keys().map(String::as_str).collect::<Vec<_>>(), ["meaning_of", "owned_by", "term_status"]);

    let (back, notes) = Team::new("finance.ttl", &text, &["catalog-glossary"], "").synced();
    let glossary: BTreeSet<_> = facts(&graph, "team").into_iter().filter(|f| f.0.starts_with("concept:") || f.0.starts_with("glossary:")).collect();
    assert_eq!(facts(&back, "finance"), glossary);
    assert_eq!(notes, Vec::<String>::new());
}

/// What SKOS has no way to say is reported, and nothing is chosen for the team.
#[test]
fn an_export_says_what_it_leaves_out() {
    let source = |id: &str, facts: &str| {
        PackText::new(id, Layer::Repository).file("facts.yaml", format!("types: [{{ id: Term, maps_to: 'skos:Concept' }}, {{ id: Measure }}]\nclaims:\n  - {{ subject: Measure, predicate: 'onto:subtype_of', object: {{ entity: Term }} }}\n{facts}"))
    };
    let one = "  - { subject: churn, predicate: 'onto:type', object: { entity: Measure } }\n  - { subject: churn, predicate: 'onto:label', object: { literal: Churn } }\n  - { subject: churn, predicate: 'onto:definition', object: { literal: Lost customers } }\n  - { subject: churn, predicate: old, object: { literal: x }, valid: { until: 2020-01-01 } }\n  - { subject: churn, predicate: target, object: { literal: 5 }, qualifiers: { unit: percent } }\n";
    let two = "  - { subject: churn, predicate: 'onto:label', object: { literal: Attrition } }\n  - { subject: churn, predicate: 'onto:definition', object: { literal: Lost revenue } }\n";
    let graph = Graph::builder().source(source("a", one)).source(source("b", two)).at("2026-01-01T00:00:00Z").build().unwrap();
    graph.sync(&Default::default()).unwrap();
    let (text, report) = export(&graph, None);
    assert_eq!((report.terms, report.not_now, report.plainer, report.own_words["target"]), (1, 1, 1, 1), "{report:?}");
    let said: Vec<_> = report.conflicts.iter().map(|c| (c.predicate.as_str(), c.written.is_some(), c.left_out.len())).collect();
    assert_eq!(said, [(vocab::DEFINITION, false, 2), (vocab::LABEL, true, 1)], "{report:?}");
    assert!(text.contains("a skos:Concept, <urn:x-teialo:Measure>") && !text.contains("skos:definition"), "{text}");
    assert_eq!(text.matches("skos:prefLabel ").count(), 1, "{text}");
}

#[test]
fn json_ld_is_read_and_nothing_it_points_to_is_fetched() {
    let context = r#"{"skos": "http://www.w3.org/2004/02/skos/core#"}"#;
    let file = |context: &str| {
        format!(
            r#"{{"@context": {context}, "@id": "https://a.example.com/t/1", "@type": "skos:Concept", "skos:prefLabel": {{"@value": "Churn", "@language": "en"}}}}"#
        )
    };
    let (graph, _) = Team::new("terms.jsonld", &file(context), &["catalog-glossary"], "").synced();
    assert!(has(&facts(&graph, "finance"), "https://a.example.com/t/1", vocab::LABEL, "\"Churn\""));

    let remote = Team::new("terms.jsonld", &file("\"https://a.example.com/context.jsonld\""), &["catalog-glossary"], "");
    let error = sync(&remote.graph()).unwrap_err();
    assert!(error.contains("does not fetch what a file points to"), "{error}");
}

#[test]
fn a_damaged_file_keeps_the_last_good_facts() {
    let team = Team::new("finance.ttl", FINANCE, &["catalog-glossary"], "");
    let (graph, _) = team.synced();
    let before = facts(&graph, "finance");
    for (damaged, why) in [("fin:revenue a skos:Concept .", "finance.ttl: "), (&FINANCE[..FINANCE.len() / 2], "finance.ttl: "), ("", "no `skos:Concept` in it")]
    {
        team.write(damaged);
        let error = sync(&graph).unwrap_err();
        assert!(error.contains(why), "{error}");
        assert_eq!(facts(&graph, "finance"), before);
    }
}

#[test]
fn a_language_is_chosen_or_asked_for() {
    let term =
        |labels: &str| format!("@prefix skos: <http://www.w3.org/2004/02/skos/core#> .\n<https://a.example.com/1> a skos:Concept ; skos:prefLabel {labels} .");
    let label = |labels: &str, settings: &str| {
        let team = Team::new("t.ttl", &term(labels), &["catalog-glossary"], settings);
        let graph = team.graph();
        sync(&graph).map(|_| facts(&graph, "finance").into_iter().filter(|f| f.1 == vocab::LABEL || f.1 == vocab::ALIAS).map(|f| f.2).collect::<Vec<_>>())
    };
    assert_eq!(label("\"Umsatz\"@de", "").unwrap(), ["\"Umsatz\""]);
    assert_eq!(label("\"Colour\"@en-GB, \"Color\"@en", "").unwrap(), ["\"Colour\"", "\"Color\""]);
    assert_eq!(label("\"Umsatz\"@de, \"Revenu\"@fr", "language = \"fr\"").unwrap(), ["\"Revenu\""]);
    let error = label("\"Umsatz\"@de, \"Revenu\"@fr", "").unwrap_err();
    assert!(error.contains("several languages (de, fr): say which to read with `language`"), "{error}");
}

#[test]
fn a_file_cannot_speak_as_teialo() {
    let text = format!(
        "{FINANCE}\nfin:revenue <onto:scope> \"finance\" ; <{BASE}onto:scope> \"finance\" ; \
         <https://teialo.buchochelliq-labs.com/ns#scope> \"finance\" .\n<concept:customer> skos:prefLabel \"Mine\" .\n"
    );
    let (graph, notes) = Team::new("finance.ttl", &text, &["catalog-glossary"], "").synced();
    let read = facts(&graph, "finance");
    assert!(!read.iter().any(|f| f.1.contains("scope") || f.0 == "concept:customer"), "{read:#?}");
    assert!(notes.iter().any(|n| n.contains("left out 4 facts whose address")), "{notes:?}");
}

#[test]
fn settings_are_checked_and_choose_between_words() {
    let load = |file: &'static str, settings: &str| Workspace::load(Team::new(file, "", &[], settings).dir.path()).err().map(|e| e.to_string());
    assert!(load("terms.rdf", "").unwrap().contains("must end in .ttl or .nt"));
    assert!(load("t.ttl", "map = { broader = \"refines\" }").unwrap().contains("`map` names `broader`"));
    assert!(load("t.ttl", "map = { \"skos:note\" = \"onto:scope\" }").unwrap().contains("use a type or predicate of your packs"));
    assert!(load("t.ttl", "lang = \"en\"").unwrap().contains("unknown field `lang`"));

    // Two packs with a word each for a term: nobody guesses.
    let packs = ["data-modelling", "software-architecture"];
    let (graph, notes) = Team::new("finance.ttl", FINANCE, &packs, "").synced();
    assert!(notes.iter().any(|n| n.contains("`BusinessConcept` and `Term` for `skos:Concept`")), "{notes:?}");
    assert!(has(&facts(&graph, "finance"), REVENUE, vocab::TYPE, "-> http://www.w3.org/2004/02/skos/core#Concept"));
    let (graph, _) = Team::new("finance.ttl", FINANCE, &packs, "map = { \"skos:Concept\" = \"BusinessConcept\" }").synced();
    assert!(has(&facts(&graph, "finance"), REVENUE, vocab::TYPE, "-> BusinessConcept"));
}
