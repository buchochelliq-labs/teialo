#![cfg(feature = "sessions")]
//! #70: a workspace taken out of Teialo and put into an empty folder says the
//! same: facts, sources, disagreements, meanings, layouts, proposals and what
//! other teams said.

use std::path::Path;

use teialo_core::{Layer, Object};
use teialo_testkit::fixture::{Fixture, fixture_not_built, ods_available, repo_root};
use teialo_workspace::digest::DigestOptions;
use teialo_workspace::feedback::{By, Problem, Verdict};
use teialo_workspace::graph::{Basis, EntityRequest, Evidence, OverviewRequest, ProposalRequest, SearchRequest, Takeout, TakeoutRequest};
use teialo_workspace::pack::{PackSource, PackText};
use teialo_workspace::{Graph, Workspace, takeout};

/// What the graph says to every question this can think of, by question.
fn answers(graph: &Graph) -> Vec<String> {
    let mut out = Vec::new();
    let mut add = |what: &str, answer: serde_json::Value| out.push(format!("{what}: {answer:#}"));
    let own = graph.workspace().proposal_target().map(|(own, _)| own.id.clone()).unwrap_or_default();
    let read = |f: &dyn Fn(&dyn teialo_store::Store) -> serde_json::Value| graph.read(|_, store| Ok(f(store))).unwrap();
    add(
        "sources",
        read(&|store| {
            store
                .sources()
                .unwrap()
                .iter()
                .map(|s| serde_json::json!([s.source_id, s.layer, s.record_count, (s.source_id != own).then_some((&s.version, &s.synced_at))]))
                .collect()
        }),
    );
    let ids = graph.read(|_, store| Ok(store.subjects()?)).unwrap();
    // Every fact and every disagreement.
    let all = graph.read(|workspace, store| {
        let resolver = workspace.resolver(Some("2026-06-01".into()));
        let schema = workspace.schema(store)?;
        let mut all = Vec::new();
        for id in &ids {
            let mut records = store.records_about(id)?;
            let view = resolver.resolve_entity(id, &records, &schema);
            for (p, c) in view.properties.iter().filter_map(|p| Some((p, p.conflict.as_ref()?))) {
                all.push(format!("{id} {} {:?} {:?}", p.predicate, c.status, c.candidates.iter().map(|v| &v.object).collect::<Vec<_>>()));
            }
            // The files of the team's own pack are written anew, so its version
            // and where a fact stands in it change. Nothing else may.
            for r in records.iter_mut().filter(|r| r.provenance.source_id == own) {
                (r.provenance.locator, r.provenance.source_version, r.provenance.retrieved_at) = (None, None, None);
            }
            all.extend(records.iter().map(|r| serde_json::to_string(r).unwrap()));
        }
        all.sort();
        Ok(all)
    });
    add("facts and disagreements", all.unwrap().into());
    // The same facts give the same answer, so of a large graph some will do.
    for id in ids.iter().step_by(ids.len().div_ceil(40).max(1)) {
        add(id, serde_json::to_value(graph.entity(EntityRequest { id: id.clone(), ..Default::default() }).unwrap()).unwrap());
    }
    add("meanings", serde_json::to_value(graph.meanings().unwrap()).unwrap());
    let mut overview = serde_json::to_value(graph.overview(OverviewRequest::default()).unwrap()).unwrap();
    // The kind and version of a restored source: `sources` above has the rest.
    overview["health"].as_object_mut().unwrap().remove("sources");
    add("overview", overview);
    add("search", serde_json::to_value(graph.search(SearchRequest { query: "customer order revenue".into(), ..Default::default() }).unwrap()).unwrap());
    let pending = graph.pending_proposals().unwrap();
    add("proposals", pending.iter().map(|p| format!("{} {:?} {:?} {:?}", p.digest, p.request, p.current, p.warnings)).collect());
    add("links", serde_json::to_value(graph.links().unwrap()).unwrap());
    let version = read(&|store| store.sources().unwrap().into_iter().find(|s| s.source_id == own).and_then(|s| s.version).into());
    let digest = graph.digest(&DigestOptions::default()).unwrap();
    add("digest", digest.replace(version.as_str().unwrap_or("no version"), "a version").into());
    out
}

/// Both give the same answers; if not, the first line that differs.
fn assert_same(name: &str, before: &Graph, after: &Graph) {
    let (before, after) = (answers(before).join("\n").replace("\\n", "\n"), answers(after).join("\n").replace("\\n", "\n"));
    before.lines().zip(after.lines()).for_each(|(before, after)| assert_eq!(before, after, "{name}"));
    assert_eq!(before, after, "{name}");
}

fn at(root: &Path) -> Graph {
    Graph::open(Workspace::load(root).unwrap()).unwrap()
}

fn restored(plan: &Takeout, dir: &Path) -> Graph {
    let (out, root) = (dir.join("out"), dir.join("new"));
    plan.write(&out).unwrap();
    takeout::restore(&out, &root).unwrap();
    at(&root)
}

#[test]
fn every_fixture_comes_back_the_same() {
    let folders = std::fs::read_dir(repo_root().join("fixtures")).unwrap().map(|e| e.unwrap().path());
    let fixtures: Vec<_> = folders.filter(|path| path.join("teialo.toml").is_file()).collect();
    assert!(fixtures.len() > 5);
    // Some are large, so all at once.
    std::thread::scope(|scope| fixtures.iter().for_each(|path| _ = scope.spawn(|| comes_back_the_same(path))));
}

fn comes_back_the_same(path: &Path) {
    let name = path.file_name().unwrap().to_str().unwrap();
    let needs_ods = std::fs::read_to_string(path.join("teialo.toml")).unwrap().contains("ODS_BIN");
    if fixture_not_built(name).is_some() || (needs_ods && !ods_available()) {
        eprintln!("skipped {name}: it needs a tool or a build that is not here");
        return;
    }
    let fixture = Fixture::new(name).unwrap();
    let graph = Graph::open(fixture.workspace().unwrap()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let plan = graph.plan_takeout(&everything()).unwrap();
    assert_same(name, &graph, &restored(&plan, dir.path()));
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

const TEAM: &str = r#"
types:
  - { id: BusinessConcept, label: Business term }
predicates:
  - { id: grain, label: one row is }
  - { id: feeds, label: feeds }
"#;

/// A team that has used everything there is: facts of every shape, a choice of
/// meaning, a layout, proposals in every state, code, a borrowed source and
/// what the teams said of each other.
fn busy(dir: &Path) -> Graph {
    let words = "entities:\n  - { id: concept:buyer, type: BusinessConcept, label: Buyer, definition: Anyone who paid., relations: [{ predicate: meaning_of, target: concept:customer }] }\n  - { id: concept:holder, type: BusinessConcept, label: Holder, relations: [{ predicate: meaning_of, target: concept:customer }] }\n";
    let own = r#"
entities:
  - { id: concept:order, type: BusinessConcept, label: "Order \"№1\"", definition: "Two\nlines, and ümläut." }
  - { id: "urn:odd id/ü#x%2F", label: Odd }
claims:
  - { subject: concept:order, predicate: onto:definition, object: { literal: Another. }, valid: { from: "2020-01-01", until: "2021-01-01" }, rationale: It was., attributed_to: "Ana Ü" }
  - { subject: concept:order, predicate: grain, object: { literal: [1, 2.50, null, { a: true }] }, authority: inferred }
  - { subject: concept:order, predicate: grain, object: { literal: 1.0 }, qualifiers: { region: EU, "n": 3 } }
  - { subject: concept:order, predicate: grain, object: { literal: true } }
  - { subject: concept:order, predicate: feeds, object: { entity: "https://example.com/a b" } }
  - { subject: concept:order, predicate: secret, object: { literal: Hush }, qualifiers: { "onto:scope": group:finance } }
  - { subject: concept:closed, predicate: onto:scope, object: { literal: group:finance } }
  - { subject: concept:closed, predicate: onto:label, object: { literal: Closed } }
  - { subject: concept:hidden, predicate: onto:label, object: { literal: Hidden }, qualifiers: { "onto:scope": group:finance } }
meanings: { concept:customer: concept:holder }
layouts:
  - { type: BusinessConcept, sections: [{ title: First, show: [grain, feeds] }] }
"#;
    let pack = |id: &str, layer: &str, path: &str| format!("[[source]]\nid = \"{id}\"\nlayer = \"{layer}\"\nkind = \"pack\"\npath = \"{path}\"\n");
    let team = |name: &str| format!("[team]\nname = \"{name}\"\nshared = \"../shared\"\nusage = true\n");
    let sales = dir.join("sales");
    write(
        &sales,
        &[
            ("teialo.toml", &(team("Sales") + &pack("facts", "repository", "facts"))),
            ("facts/f.yaml", "entities: [{ id: concept:order, definition: By Sales. }]\n"),
        ],
    );
    std::fs::create_dir(dir.join("shared")).unwrap();
    let sales = at(&sales);
    sales.sync(&Default::default()).unwrap();
    sales.publish(&sales.plan_publication("facts", None, false).unwrap()).unwrap();

    let root = dir.join("team");
    let toml = format!(
        "[resolution]\nmode = \"priority\"\npriority = [\"repo\", \"words\", \"away\"]\n[export]\nbase = \"https://data.example.com/\"\nlicense = \"https://creativecommons.org/licenses/by/4.0/\"\n{}{}{}{}",
        team("Finance"),
        pack("words", "central", "words"),
        pack("repo", "repository", ".ontology"),
        pack("away", "central", "away")
    );
    let files = [("teialo.toml", toml.as_str()), ("words/vocabulary.yaml", TEAM), ("words/w.yaml", words), (".ontology/own.yaml", own)];
    write(&root, &files);
    write(
        &root,
        &[
            ("away/a.yaml", "entities: []\n"),
            ("model.sql", "select 1\nwhere status = 'paid'\n"),
            (".ontology/pack.toml", "name = \"finance\"\nversion = \"1.2.0\"\n"),
        ],
    );
    let graph = at(&root);
    graph.sync(&Default::default()).unwrap();
    let graph = {
        graph.borrow_facts(&graph.look_at_loan("sales/facts").unwrap()).unwrap();
        at(&root)
    };
    graph.sync(&Default::default()).unwrap();
    assert_eq!(graph.gather_feedback().unwrap(), Vec::<String>::new());
    let theirs = graph.facts_to_judge("concept:order", Some("definition"), false).unwrap().remove(0).fact;
    graph.judge(&theirs, &Verdict::Challenged { problem: Problem::OutOfDate, reason: "Not since May.".into() }).unwrap();
    graph.rate(std::slice::from_ref(&theirs), By::Person, true).unwrap();
    graph.send_feedback(&graph.waiting_feedback().unwrap().agreed).unwrap();

    let propose = |subject: &str, value: &str, evidence: Vec<Evidence>| {
        let request = ProposalRequest {
            subject: subject.into(),
            predicate: "grain".into(),
            object: Object::Literal(value.into()),
            qualifiers: Default::default(),
            valid: Default::default(),
            rationale: "It says so.".into(),
            evidence,
        };
        graph.propose(request).unwrap().digest
    };
    let code = Evidence { file: "model.sql".into(), lines: "2".into(), basis: Basis::Stated, commit: None, fingerprint: None };
    graph.accept_proposal(&propose("concept:buyer", "one row per person", vec![code]), "Ana").unwrap();
    graph.reject_proposal(&propose("concept:buyer", "one row per day", vec![])).unwrap();
    propose("concept:holder", "one row per account", vec![]);
    propose("concept:hidden", "one row per person in it", vec![]);
    graph.sync(&Default::default()).unwrap();
    graph
}

fn everything() -> TakeoutRequest {
    TakeoutRequest { restricted: true, base: None }
}

fn file<'a>(plan: &'a Takeout, name: &str) -> &'a str {
    std::str::from_utf8(plan.files.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no {name}")).content()).unwrap()
}

#[test]
fn a_busy_workspace_comes_back_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let graph = busy(dir.path());
    let plan = graph.plan_takeout(&everything()).unwrap();
    let names: Vec<&str> = plan.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names[..3], ["README.md", "graph.jsonld", "workspace.json"]);
    let back = restored(&plan, dir.path());
    assert_same("busy", &graph, &back);

    // All that is not a fact, too: a second export says the same.
    let settings = |plan: &Takeout| {
        let mut value: serde_json::Value = serde_json::from_str(file(plan, "workspace.json")).unwrap();
        value.as_object_mut().unwrap().remove("exported_at");
        value["own_pack"]["accepted"].as_array_mut().unwrap().sort_by_key(|a| a.to_string());
        value
    };
    let first = settings(&plan);
    assert_eq!(first, settings(&back.plan_takeout(&everything()).unwrap()));
    assert_eq!(first["meanings"]["concept:customer"], "concept:holder");
    assert_eq!(first["layouts"][0]["sections"][0]["title"], "First");
    assert_eq!(first["own_pack"]["accepted"][0]["evidence"][0]["file"], "model.sql");
    assert_eq!(first["proposals"].as_array().unwrap().len(), 4);
    assert!(first["feedback"].to_string().contains("Not since May."), "{first:#}");
    // Where the teams share files is this machine's.
    assert!(!plan.files.iter().any(|f| String::from_utf8_lossy(f.content()).contains("../shared")));

    // The team goes on: a new fact and a decision land in its own pack.
    let waiting = back.pending_proposals().unwrap().remove(0).digest;
    back.accept_proposal(&waiting, "Ana").unwrap();
    back.sync(&Default::default()).unwrap();
    assert!(back.entity(EntityRequest { id: "concept:holder".into(), ..Default::default() }).unwrap().facts.iter().any(|f| f.contains("one row per account")));
}

#[test]
fn what_is_restricted_is_named_and_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let graph = busy(dir.path());
    let plan = graph.plan_takeout(&TakeoutRequest::default()).unwrap();
    assert_eq!(plan.restricted, ["concept:closed onto:label", "concept:closed onto:scope", "concept:hidden onto:label", "concept:order secret"]);
    for file in &plan.files {
        let text = String::from_utf8_lossy(file.content());
        assert!(!["Hush", "hidden", "closed"].iter().any(|word| text.contains(word)), "{}:\n{text}", file.name);
    }
    for told in ["4 restricted facts", "1 proposal about something restricted"] {
        assert!(plan.not_here.iter().any(|n| n.contains(told)) && file(&plan, "README.md").contains(told), "{told}: {:?}", plan.not_here);
    }
    // With them, only the two whole files have them, and they stay restricted.
    let all = graph.plan_takeout(&everything()).unwrap();
    let with: Vec<&str> = all.files.iter().filter(|f| String::from_utf8_lossy(f.content()).contains("Hush")).map(|f| f.name.as_str()).collect();
    assert_eq!(with, ["graph.jsonld"]);
    assert_eq!(restored(&all, dir.path()).plan_takeout(&TakeoutRequest::default()).unwrap().restricted, plan.restricted);
}

#[test]
fn nothing_is_written_unless_all_of_it_can_be() {
    let dir = tempfile::tempdir().unwrap();
    let plan = busy(dir.path()).plan_takeout(&everything()).unwrap();
    let out = dir.path().join("out");
    plan.write(&out).unwrap();
    assert!(plan.write(&out).unwrap_err().to_string().contains("is not empty"));
    let good = |name: &str| std::fs::read_to_string(out.join(name)).unwrap();
    let (graph, settings) = (good("graph.jsonld"), good("workspace.json"));
    let root = dir.path().join("new");
    let cases = [
        ("graph.jsonld", graph.replace("Anyone who paid.", "Anyone at all."), "was changed after it was exported"),
        ("graph.jsonld", "{}".into(), "not a JSON-LD file that Teialo wrote"),
        ("graph.jsonld", graph[..graph.len() / 2].into(), "graph.jsonld"),
        ("workspace.json", settings.replace("\"format\": 1", "\"format\": 2"), "this Teialo reads format 1"),
        ("workspace.json", settings.replacen("\"id\": \"words\"", "\"id\": \"other\"", 1), "do not have the same sources"),
        ("workspace.json", settings.replacen("\"meanings\"", "\"unknown\": 1, \"meanings\"", 1), "unknown field"),
    ];
    for (name, text, expected) in cases {
        let kept = good(name);
        std::fs::write(out.join(name), text).unwrap();
        let error = takeout::restore(&out, &root).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
        assert!(!root.exists(), "{expected}");
        std::fs::write(out.join(name), kept).unwrap();
    }
    takeout::restore(&out, &root).unwrap();
    assert!(takeout::restore(&out, &root).unwrap_err().to_string().contains("restore into an empty folder"));
}

/// A program's own graph has no pack to write to, and a restored one gets one.
#[test]
fn a_graph_a_program_made_becomes_a_workspace() {
    let words = "entities:\n  - { id: concept:buyer, label: Buyer, relations: [{ predicate: meaning_of, target: concept:customer }] }\n  - { id: concept:holder, label: Holder, relations: [{ predicate: meaning_of, target: concept:customer }] }\n";
    let vocabulary = PackSource::new("vocabulary", Layer::Central, repo_root().join("packs/data-modelling"));
    let made =
        Graph::builder().source(vocabulary).source(PackText::new("repo", Layer::Central).file("w.yaml", words)).meaning("concept:customer", "concept:holder");
    let graph = made.build().unwrap();
    graph.sync(&Default::default()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let back = restored(&graph.plan_takeout(&everything()).unwrap(), dir.path());
    assert_eq!(back.workspace().proposal_target().unwrap().0.id, "repo2");
    let meanings = |graph: &Graph| serde_json::to_value(graph.meanings().unwrap()).unwrap();
    assert_eq!(meanings(&graph), meanings(&back));
}
