//! The JSON-LD export, read by a JSON-LD processor that knows nothing of
//! Teialo: every record comes back as its source gave it, and what holds now
//! is there in standard vocabularies.

#![cfg(feature = "sessions")]

use std::collections::{BTreeMap, BTreeSet};

use oxjsonld::JsonLdParser;
use oxrdf::{GraphName, Quad, Term};
use serde_json::{Value, json};
use teialo_core::{Authority, Claim, Layer, Object, Provenance, Record, Validity, vocab};
use teialo_store::SourceState;
use teialo_testkit::Fixture;
use teialo_testkit::fixture::{fixture_not_built, ods_available, repo_root};
use teialo_workspace::export::{DEFAULT_BASE, NS};
use teialo_workspace::graph::{ExportReport, ExportRequest, Grants, Graph};
use teialo_workspace::pack::PackText;
use teialo_workspace::{GraphBuilder, SyncOptions, SyncOutcome};

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const PROV: &str = "http://www.w3.org/ns/prov#";
const SKOS: &str = "http://www.w3.org/2004/02/skos/core#";

fn export(graph: &Graph, request: &ExportRequest) -> (Vec<Quad>, ExportReport, String) {
    let mut out = Vec::new();
    let report = graph.export_jsonld(request, &mut out).unwrap();
    let quads = JsonLdParser::new().for_slice(&out).collect::<Result<Vec<_>, _>>().unwrap();
    (quads, report, String::from_utf8(out).unwrap())
}

fn synced(builder: GraphBuilder) -> Graph {
    let graph = builder.build().unwrap();
    for report in graph.sync(&SyncOptions::default()).unwrap() {
        assert!(matches!(report.outcome, SyncOutcome::Synced { .. }), "{report:?}");
    }
    graph
}

/// The triples of an export, by graph, subject and property.
#[derive(Default)]
struct Rdf {
    base: String,
    quads: BTreeMap<(String, String), BTreeMap<String, Vec<Term>>>,
}

impl Rdf {
    fn new(quads: &[Quad], base: &str) -> Self {
        let mut out = Self { base: base.into(), quads: BTreeMap::new() };
        for q in quads {
            let graph = match &q.graph_name {
                GraphName::NamedNode(n) => n.as_str().to_string(),
                _ => String::new(),
            };
            // A thing with no name of its own, such as a distribution.
            let subject = match Term::from(q.subject.clone()) {
                Term::BlankNode(n) => n.to_string(),
                named => iri(&named),
            };
            out.quads.entry((graph, subject)).or_default().entry(q.predicate.as_str().to_string()).or_default().push(q.object.clone());
        }
        out
    }

    fn id(&self, iri: &str) -> String {
        let decode = |text: &str| {
            let mut bytes = Vec::new();
            let mut rest = text.as_bytes();
            while let [first, tail @ ..] = rest {
                if *first == b'%' {
                    bytes.push(u8::from_str_radix(std::str::from_utf8(&tail[..2]).unwrap(), 16).unwrap());
                    rest = &tail[2..];
                } else {
                    bytes.push(*first);
                    rest = tail;
                }
            }
            String::from_utf8(bytes).unwrap()
        };
        if let Some(term) = iri.strip_prefix(NS) {
            return format!("onto:{}", decode(term));
        }
        iri.strip_prefix(&self.base).map_or_else(|| iri.to_string(), decode)
    }

    /// The sources and records, from nothing but the triples.
    fn read(&self) -> BTreeMap<String, (SourceState, Vec<Record>)> {
        let mut out = BTreeMap::new();
        for ((graph, source), node) in &self.quads {
            let one = |p: &str| node.get(p).map(|v| text(&v[0]));
            let Some(id) = source.strip_prefix(&format!("{}source/", self.base)).filter(|_| graph.is_empty()) else { continue };
            let mut records = Vec::new();
            for ((_, claim), node) in self.quads.range((source.clone(), String::new())..).take_while(|((g, _), _)| g == source) {
                if node.contains_key(&format!("{RDF}subject")) {
                    records.push(self.record(id, serde_json::from_value(json!(one(&format!("{NS}layer")))).unwrap(), node));
                    assert_eq!(*claim, format!("{}claim/{}", self.base, records.last().unwrap().claim.id()));
                }
            }
            let state = SourceState {
                source_id: id.to_string(),
                kind: one(&format!("{NS}kind")).unwrap(),
                layer: serde_json::from_value(json!(one(&format!("{NS}layer")))).unwrap(),
                version: one(&format!("{NS}version")),
                synced_at: one(&format!("{PROV}generatedAtTime")).unwrap(),
                record_count: records.len(),
            };
            out.insert(id.to_string(), (state, records));
        }
        out
    }

    fn record(&self, source: &str, layer: Layer, node: &BTreeMap<String, Vec<Term>>) -> Record {
        let of = |ns: &str, name: &str| {
            node.get(&format!("{ns}{name}")).map(|values| {
                assert!(name == "wasDerivedFrom" || values.len() == 1, "{name}: {values:?}");
                &values[0]
            })
        };
        let own = |name: &str| of(NS, name).map(text);
        let claims = format!("{}claim/", self.base);
        let agents = format!("{}agent/", self.base);
        Record {
            claim: Claim {
                subject: self.id(&iri(of(RDF, "subject").unwrap())),
                predicate: self.id(&iri(of(RDF, "predicate").unwrap())),
                object: match of(RDF, "object").unwrap() {
                    Term::Literal(l) if l.datatype().as_str().ends_with("#string") => Object::Literal(l.value().into()),
                    Term::Literal(l) => Object::Literal(serde_json::from_str(l.value()).unwrap()),
                    entity => Object::Entity(self.id(&iri(entity))),
                },
                qualifiers: own("qualifiers").map(|q| serde_json::from_str(&q).unwrap()).unwrap_or_default(),
                valid: Validity { from: own("valid_from"), until: own("valid_until") },
            },
            provenance: Provenance {
                locator: own("locator"),
                source_version: own("source_version"),
                retrieved_at: own("retrieved_at"),
                rationale: own("rationale"),
                attributed_to: of(PROV, "wasAttributedTo").map(|agent| self.id(&iri(agent).replace(&agents, &self.base))),
                derived_from: node
                    .get(&format!("{PROV}wasDerivedFrom"))
                    .into_iter()
                    .flatten()
                    .map(|claim| self.id(&iri(claim).replace(&claims, &self.base)))
                    .collect(),
                ..Provenance::new(source, layer, serde_json::from_value::<Authority>(json!(own("authority"))).unwrap())
            },
        }
    }

    /// What `source` says plainly of `id`, with `property`.
    fn plain(&self, source: &str, id: &str, property: &str) -> BTreeSet<String> {
        let node = self.quads.get(&(format!("{}source/{source}", self.base), format!("{}{id}", self.base)));
        node.and_then(|n| n.get(property))
            .into_iter()
            .flatten()
            .map(|t| match t {
                Term::Literal(_) => text(t),
                Term::BlankNode(n) => n.to_string(),
                named => iri(named),
            })
            .collect()
    }
}

fn iri(term: &Term) -> String {
    match term {
        Term::NamedNode(n) => n.as_str().to_string(),
        other => panic!("not an IRI: {other}"),
    }
}

fn text(term: &Term) -> String {
    match term {
        Term::Literal(l) => l.value().to_string(),
        other => panic!("not a literal: {other}"),
    }
}

/// The export of `graph` holds exactly what its store does.
fn assert_round_trips(graph: &Graph, what: &str, base: Option<&str>) -> Rdf {
    let (quads, report, _) = export(graph, &ExportRequest { base: base.map(Into::into), ..Default::default() });
    let rdf = Rdf::new(&quads, base.unwrap_or(DEFAULT_BASE));
    let back = rdf.read();
    graph
        .read(|_, store| {
            let states = store.sources()?;
            assert_eq!(states.iter().map(|s| &s.source_id).collect::<Vec<_>>(), back.keys().collect::<Vec<_>>(), "{what}");
            let mut kept: BTreeMap<String, Vec<Record>> = BTreeMap::new();
            for id in store.subjects()? {
                for r in store.records_about(&id)? {
                    kept.entry(r.provenance.source_id.clone()).or_default().push(r);
                }
            }
            for state in states {
                let mut kept = kept.remove(&state.source_id).unwrap_or_default();
                let (got, mut records) = back[&state.source_id].clone();
                assert_eq!(got, SourceState { record_count: kept.len(), ..state.clone() }, "{what}");
                assert_eq!(report.sources[&state.source_id], kept.len(), "{what}");
                for list in [&mut kept, &mut records] {
                    list.iter_mut().for_each(|r| r.provenance.derived_from.sort());
                    list.sort_by_key(|r| r.claim.id());
                }
                assert_eq!(kept, records, "{what}: {}", state.source_id);
            }
            Ok(())
        })
        .unwrap();
    rdf
}

#[test]
fn every_fixture_round_trips_through_a_json_ld_processor() {
    let mut names: Vec<String> = std::fs::read_dir(repo_root().join("fixtures"))
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.path().join("teialo.toml").exists())
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    names.sort();
    let mut seen = 0;
    for name in names {
        let config = std::fs::read_to_string(repo_root().join("fixtures").join(&name).join("teialo.toml")).unwrap();
        if let Some(why) = fixture_not_built(&name).or_else(|| (config.contains("ODS_BIN") && !ods_available()).then(|| format!("{name} needs OpenDataSuite")))
        {
            eprintln!("skipped: {why}");
            continue;
        }
        let fixture = Fixture::new(&name).unwrap();
        assert_round_trips(&Graph::open(fixture.workspace().unwrap()).unwrap(), &name, None);
        seen += 1;
    }
    assert!(seen >= 3, "only {seen} fixtures were exported");
}

const PACK: &str = r"
types:
  - { id: Concept, label: Concept, maps_to: skos:Concept }
predicates:
  - { id: refines, range: Concept, maps_to: skos:broader }
  - { id: note, range: literal, maps_to: dcterms:description }
  - { id: aim, range: Concept, maps_to: https://example.org/terms#aim }
  - { id: at, range: literal, maps_to: dcat:distribution }
entities:
  - id: concept:order
    type: Concept
    label: Order
    definition: A confirmed purchase.
    aliases: [purchase]
    properties: { note: Paid for., grain: one row per order, at: https://data.example.org/orders }
    relations:
      - { predicate: refines, target: concept:event }
      - { predicate: refines, target: concept:old, valid: { until: '2020-01-01' } }
      - { predicate: aim, target: https://example.org/goal }
";

#[test]
fn facts_that_hold_are_said_in_standard_terms() {
    let proposed = PackText::new("ideas", Layer::Local).authority(Authority::Proposed).file("i.yaml", "entities: [{ id: concept:order, label: Sale }]");
    let graph = synced(Graph::builder().source(PackText::new("repo", Layer::Repository).file("a.yaml", PACK)).source(proposed).at("2026-01-01T00:00:00Z"));
    let rdf = assert_round_trips(&graph, "standard terms", None);
    let said = |id: &str, property: &str| rdf.plain("repo", id, property).into_iter().collect::<Vec<_>>();
    let id = |id: &str| format!("{DEFAULT_BASE}{id}");
    // An address is on a distribution, as DCAT has it, not on the thing itself.
    let distribution = said("concept:order", "http://www.w3.org/ns/dcat#distribution").remove(0);
    let distribution = &rdf.quads[&(id("source/repo"), distribution)];
    assert_eq!(iri(&distribution["http://www.w3.org/ns/dcat#accessURL"][0]), "https://data.example.org/orders");
    assert!(said("at", "http://www.w3.org/2000/01/rdf-schema#subPropertyOf").is_empty());
    let order = "concept:order";
    assert_eq!(said(order, &format!("{RDF}type")), [format!("{SKOS}Concept"), id("Concept")]);
    assert_eq!(said(order, &format!("{SKOS}prefLabel")), ["Order"]);
    assert_eq!(said(order, &format!("{SKOS}altLabel")), ["purchase"]);
    assert_eq!(said(order, &format!("{SKOS}definition")), ["A confirmed purchase."]);
    assert_eq!(said(order, &format!("{SKOS}broader")), [id("concept:event")], "not the one that has ended");
    assert_eq!(said(order, "http://purl.org/dc/terms/description"), ["Paid for."]);
    assert_eq!(said(order, "https://example.org/terms#aim"), ["https://example.org/goal"]);
    assert_eq!(said(order, &id("grain")), ["one row per order"], "a predicate no pack maps keeps its own name");
    // The mapping itself is there, for a tool that wants the team's terms.
    let rdfs = "http://www.w3.org/2000/01/rdf-schema#";
    assert_eq!(said("refines", &format!("{rdfs}subPropertyOf")), [format!("{SKOS}broader")]);
    assert_eq!(said("Concept", &format!("{rdfs}subClassOf")), [format!("{SKOS}Concept")]);
    assert_eq!(rdf.plain("ideas", order, &format!("{SKOS}prefLabel")).len(), 0, "a proposal is not said to be true");
}

#[test]
fn awkward_facts_survive() {
    let ids = [
        "a b/c#d",
        "ütf ✓",
        "100%",
        "%41",
        "A",
        "onto:Type",
        "onto:odd one",
        "http://example.org/x?y=%20#z",
        "http://not an address",
        "source/x",
        "claim:1",
        "https://data.example.com/o/A",
        "../up",
        "@id",
    ];
    let mut claims: Vec<Claim> = ids.iter().flat_map(|id| [Claim::literal(*id, "p", *id), Claim::relation("all", *id, *id)]).collect();
    let values = [
        json!(null),
        json!(true),
        json!(1.5),
        json!(1e300),
        json!(u64::MAX),
        json!(i64::MIN),
        json!(["a", 1.0]),
        json!({"b": {"c": null}}),
        json!(""),
        json!("two\nlines \u{1} \"q\""),
        json!("5"),
    ];
    claims.extend(values.into_iter().enumerate().map(|(i, v): (usize, Value)| Claim::literal("values", format!("v{i}"), v)));
    let mut qualified = Claim::relation("a", "to", "b");
    qualified.qualifiers = BTreeMap::from([("n".into(), json!(1.0)), ("why".into(), json!(["x", null]))]);
    qualified.valid = Validity { from: Some("2025".into()), until: Some("2027-01-01T00:00:00+02:00".into()) };
    claims.push(qualified.clone());
    let info = |id: &str| teialo_core::SourceInfo { id: id.into(), kind: "test".into(), layer: Layer::Local };
    struct Given(teialo_core::SourceInfo, Vec<Record>);
    impl teialo_core::Source for Given {
        fn info(&self) -> teialo_core::SourceInfo {
            self.0.clone()
        }
        fn fetch(&self, _: Option<&str>) -> Result<teialo_core::Page, teialo_core::SourceError> {
            Ok(teialo_core::Page { records: self.1.clone(), ..Default::default() })
        }
    }
    let provenance = Provenance {
        locator: Some("f.yaml#x y".into()),
        rationale: Some("Because.".into()),
        attributed_to: Some("Ana Ü. / team".into()),
        derived_from: vec![qualified.id(), "v1:other".into()],
        retrieved_at: Some("last week".into()),
        ..Provenance::new("odd", Layer::Local, Authority::Inferred)
    };
    let records = claims.into_iter().map(|claim| Record { claim, provenance: provenance.clone() }).collect();
    // Two sources that say the same stay two statements.
    let same = Record { claim: qualified, provenance: Provenance::new("other", Layer::Local, Authority::Observed) };
    let graph = synced(Graph::builder().source(Given(info("odd"), records)).source(Given(info("other"), vec![same])));
    assert_round_trips(&graph, "odd", None);
    // Under an address of the team's own too, where an id can be one under it.
    assert_round_trips(&graph, "odd", Some("https://data.example.com/o/"));
}

#[test]
fn restricted_facts_are_left_out_and_counted() {
    let mut secret = Claim::literal("concept:account", "rule", "Credit above 50,000 needs sign-off.");
    secret.qualifiers.insert(vocab::SCOPE.into(), json!("field:credit"));
    let claims = vec![
        secret,
        Claim::literal("concept:account", vocab::LABEL, "Account"),
        Claim::literal("concept:write_off", vocab::SCOPE, "object:write_off"),
        Claim::literal("concept:write_off", vocab::LABEL, "Write-off"),
        Claim::relation("concept:account", "has", "concept:write_off"),
    ];
    let graph = synced(Graph::builder().claims("crm", Layer::Repository, Authority::Declared, claims));
    // Whoever exports: a reader who may see them could still send the file on.
    let all = Grants::new(["field:credit", "object:write_off"]);
    for graph in [&graph, &graph.for_reader(all), &graph.for_reader(Grants::default())] {
        let (_, report, text) = export(graph, &ExportRequest::default());
        assert_eq!((report.sources["crm"], report.withheld), (1, 4));
        assert!(text.contains("Account"));
        for hidden in ["50,000", "field:credit", "write_off", "Write-off"] {
            assert!(!text.contains(hidden), "{hidden}");
        }
    }
}

#[test]
fn an_export_can_be_limited_and_is_the_same_each_time() {
    let fixture = Fixture::new("paths").unwrap();
    let graph = Graph::open(fixture.workspace().unwrap()).unwrap();
    let (_, all, first) = export(&graph, &ExportRequest::default());
    assert_eq!(first, export(&graph, &ExportRequest::default()).2);
    assert!(all.sources.len() > 1);
    let one = all.sources.keys().next().unwrap();
    let (_, report, _) = export(&graph, &ExportRequest { sources: Some(vec![one.clone()]), ..Default::default() });
    assert_eq!(report.sources, BTreeMap::from([(one.clone(), all.sources[one])]));
    for request in
        [ExportRequest { sources: Some(vec!["nope".into()]), ..Default::default() }, ExportRequest { base: Some("ontology".into()), ..Default::default() }]
    {
        assert_eq!(graph.export_jsonld(&request, &mut Vec::new()).unwrap_err().code(), "invalid_request");
    }
}

#[test]
fn a_mapping_to_an_unknown_vocabulary_is_refused() {
    let pack = PackText::new("repo", Layer::Repository).file("a.yaml", "types: [{ id: Concept, maps_to: skoss:Concept }]");
    let graph = Graph::builder().source(pack).build().unwrap();
    let SyncOutcome::Failed { error, code } = graph.sync(&SyncOptions::default()).unwrap().remove(0).outcome else { panic!("synced") };
    assert_eq!(code, "source_invalid");
    assert!(error.contains("`Concept`") && error.contains("skoss:Concept") && error.contains("skos"), "{error}");
}

/// Every term an export can use is described where its address leads.
#[test]
fn the_vocabulary_is_documented() {
    let doc = std::fs::read_to_string(repo_root().join("docs/VOCABULARY.md")).unwrap();
    let described: BTreeSet<&str> = doc.lines().filter_map(|l| l.strip_prefix("### ")).collect();
    let code = std::fs::read_to_string(repo_root().join("crates/teialo-workspace/src/export.rs")).unwrap();
    let reserved = std::fs::read_to_string(repo_root().join("crates/teialo-core/src/vocab.rs")).unwrap();
    let terms = |text: &str, mark: &str| -> Vec<String> {
        text.split(mark)
            .skip(1)
            .map(|rest| rest.chars().take_while(|c| c.is_ascii_alphabetic() || *c == '_').collect())
            .filter(|t: &String| !t.is_empty())
            .collect()
    };
    let used: BTreeSet<String> = terms(&code, "\"teialo:").into_iter().chain(terms(&reserved, "\"onto:")).collect();
    assert!(used.len() > 20, "{used:?}");
    for term in &used {
        assert!(described.contains(term.as_str()), "docs/VOCABULARY.md does not describe `{term}`");
    }
}
