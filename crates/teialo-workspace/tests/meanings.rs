//! One word, several meanings (#54): teams that count the same thing
//! differently are all right, and an answer says which meaning it used.

use std::path::Path;

use teialo_core::{Authority, Claim, Layer, Object};
use teialo_store::MemoryStore;
use teialo_workspace::graph::{ContextRequest, EntityRequest, Grants, Graph, GraphBuilder, NewFact, OverviewRequest, ProposalRequest, SearchRequest};
use teialo_workspace::pack::{PackSource, PackText};
use teialo_workspace::{Workspace, digest::DigestOptions};

const WORD: &str = "concept:customer";

const MEANINGS: &str = r#"
entities:
  - { id: concept:buyer, type: BusinessConcept, label: Buyer, definition: A person who placed an order., relations: [{ predicate: meaning_of, target: concept:customer }] }
  - { id: concept:account-holder, type: BusinessConcept, label: Account holder, definition: A company with an account., relations: [{ predicate: meaning_of, target: concept:customer }] }
  - { id: concept:subscriber, type: BusinessConcept, label: Subscriber, definition: Someone who gets the newsletter., relations: [{ predicate: meaning_of, target: concept:customer }] }
  - { id: table:health_scores, type: DataAsset, relations: [{ predicate: counts, target: concept:account-holder }] }
  - { id: measure:buyers, type: DataAsset, relations: [{ predicate: counts, target: concept:buyer }] }
  - { id: measure:repeat_buyers, type: DataAsset, relations: [{ predicate: counts, target: concept:buyer }] }
  - { id: measure:customers, type: DataAsset, relations: [{ predicate: counts, target: concept:customer }] }
"#;

fn default(meaning: &str) -> String {
    format!("entities:\n  - {{ id: {WORD}, relations: [{{ predicate: default_meaning, target: '{meaning}' }}] }}\n")
}

fn text(id: &str, layer: Layer, yaml: impl Into<String>) -> PackText {
    PackText::new(id, layer).file("pack.yaml", yaml)
}

fn with(sources: Vec<PackText>) -> GraphBuilder {
    let vocabulary = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/data-modelling");
    let mut builder = Graph::builder().source(PackSource::new("vocabulary", Layer::Central, vocabulary));
    for source in sources {
        builder = builder.source(source);
    }
    builder
}

fn built(builder: GraphBuilder) -> Graph {
    let graph = builder.build().unwrap();
    graph.sync(&Default::default()).unwrap();
    graph
}

fn shared() -> PackText {
    text("shared", Layer::Central, MEANINGS)
}

fn entity(graph: &Graph, id: &str) -> teialo_workspace::graph::EntityResponse {
    graph.entity(EntityRequest { id: id.into(), ..Default::default() }).unwrap()
}

fn context(graph: &Graph, ids: &[&str]) -> teialo_workspace::graph::ContextResponse {
    graph.context(ContextRequest { ids: ids.iter().map(|id| id.to_string()).collect(), depth: Some(1), ..Default::default() }).unwrap()
}

#[test]
fn two_teams_get_their_own_meaning_and_are_told_of_the_others() {
    let sources = || vec![shared(), text("default", Layer::Central, default("concept:buyer"))];
    let finance = built(with(sources()));
    let success = built(with(sources()).meaning(WORD, "concept:account-holder"));
    for (graph, meaning, why) in
        [(&finance, "concept:buyer", "the shared default (default); this team has not chosen"), (&success, "concept:account-holder", "this team's choice")]
    {
        for words in [entity(graph, WORD).meanings, context(graph, &[WORD]).meanings, graph.meanings().unwrap()] {
            assert_eq!(words.len(), 1);
            let word = &words[0];
            assert_eq!((word.chosen.as_deref(), word.why.as_str()), (Some(meaning), why));
            assert!(word.meanings[0].starts_with(&format!("{meaning} ")), "the one to use comes first: {:?}", word.meanings);
            assert_eq!(word.meanings.len(), 3, "every meaning is named");
            for definition in ["placed an order", "has an account|with an account", "newsletter"] {
                assert!(definition.split('|').any(|d| word.meanings.iter().any(|m| m.contains(d))), "how they differ: {:?}", word.meanings);
            }
        }
        // Asking about the word brings what it means here, and not the other teams' meanings.
        let answer = context(graph, &[WORD]);
        let ids: Vec<&str> = answer.entities.iter().map(|e| e.id.as_str()).collect();
        assert!(ids.starts_with(&[WORD, meaning]), "{ids:?}");
        assert!(!ids.contains(&"concept:subscriber"), "{ids:?}");
        let note = format!("3 meanings; here it means {meaning}");
        let hits = graph.search(SearchRequest { query: "customer".into(), ..Default::default() }).unwrap().hits;
        assert!(hits.iter().any(|h| h.id == WORD && h.summary.as_deref().is_some_and(|s| s.starts_with(&note))), "{hits:?}");
        assert!(graph.overview(OverviewRequest::default()).unwrap().concepts.iter().any(|c| c.contains(&note)));
        assert!(graph.digest(&DigestOptions::default()).unwrap().contains(&note));
        let pages = graph.wiki_pages().unwrap();
        let page = pages.values().find(|p| p.contains("## Meanings")).unwrap();
        assert!(page.contains("Here it means [") && page.contains("newsletter"), "{page}");
    }
    // One of the meanings names the word and the rest, too.
    let buyer = entity(&success, "concept:buyer");
    assert_eq!(buyer.meanings[0].chosen.as_deref(), Some("concept:account-holder"));
}

#[test]
fn source_priority_never_drops_a_meaning() {
    // Three teams, one meaning each, and an order between them.
    let team = |id: &str, concept: &str| {
        text(
            id,
            Layer::Repository,
            format!("entities:\n  - {{ id: 'concept:{concept}', type: BusinessConcept, relations: [{{ predicate: meaning_of, target: {WORD} }}] }}\n"),
        )
    };
    let graph = built(with(vec![team("a", "buyer"), team("b", "account-holder"), team("c", "subscriber")]).priority(["c", "b", "a"]));
    let word = &graph.meanings().unwrap()[0];
    assert_eq!(word.meanings, ["concept:account-holder", "concept:buyer", "concept:subscriber"]);
    assert_eq!(word.chosen, None, "having priority is not being chosen");
}

#[test]
fn with_no_choice_and_no_default_the_agent_asks() {
    let graph = built(with(vec![shared()]));
    let word = &entity(&graph, WORD).meanings[0];
    assert_eq!(word.chosen, None);
    assert!(word.why.contains("ask the user which one they mean, do not guess"), "{}", word.why);
    assert!(!serde_json::to_string(word).unwrap().contains("\"use\""));
}

#[test]
fn only_a_central_source_sets_the_default() {
    let graph = built(with(vec![shared(), text("team", Layer::Repository, default("concept:buyer"))]));
    let word = &entity(&graph, WORD).meanings[0];
    assert_eq!(word.chosen, None);
    assert!(word.why.contains("team states another default, which is not used"), "{}", word.why);
    // The central pack's stands, whatever a team states and has priority over.
    let both = with(vec![shared(), text("default", Layer::Central, default("concept:buyer")), text("team", Layer::Repository, default("concept:subscriber"))]);
    assert_eq!(entity(&built(both.priority(["team", "default"])), WORD).meanings[0].chosen.as_deref(), Some("concept:buyer"));

    // Two central ones that differ: the priority says, or nobody does.
    let two = || with(vec![shared(), text("one", Layer::Central, default("concept:buyer")), text("two", Layer::Central, default("concept:subscriber"))]);
    let word = entity(&built(two()), WORD).meanings.remove(0);
    assert!(word.chosen.is_none() && word.why.contains("the shared sources state different defaults"), "{}", word.why);
    assert_eq!(entity(&built(two().priority(["two", "one"])), WORD).meanings[0].chosen.as_deref(), Some("concept:subscriber"));
}

#[test]
fn an_answer_that_mixes_meanings_says_so() {
    let graph = built(with(vec![shared()]));
    let mixed = context(&graph, &["table:health_scores", "measure:buyers"]);
    assert_eq!(mixed.mixed_meanings.len(), 1);
    let warning = &mixed.mixed_meanings[0];
    assert!(warning.contains("table:health_scores → concept:account-holder") && warning.contains("measure:buyers → concept:buyer"), "{warning}");
    // It is there however little room there is.
    let small =
        graph.context(ContextRequest { ids: vec!["table:health_scores".into(), "measure:buyers".into()], max_chars: Some(500), ..Default::default() }).unwrap();
    assert_eq!(small.mixed_meanings.len(), 1);
    // The same meaning twice is not a mix; a bare `customer` may be another.
    assert!(context(&graph, &["measure:buyers", "measure:repeat_buyers"]).mixed_meanings.is_empty());
    let bare = context(&graph, &["measure:buyers", "measure:customers"]).mixed_meanings;
    assert!(bare[0].contains("measure:customers without saying which"), "{bare:?}");
    // What counts a meaning tells which word it is one meaning of.
    assert!(entity(&graph, "measure:buyers").meanings[0].word.starts_with(WORD));
}

#[test]
fn a_pack_from_another_domain_names_its_own_relationships() {
    let hospital = text(
        "hospital",
        Layer::Central,
        r#"
types: [{ id: Term }, { id: Report }]
behaviours: [{ section: Words, types: [Term], meanings: { of: sense_of, counted_by: tallies, default: usual_sense } }]
entities:
  - { id: term:admission, type: Term, label: Admission, relations: [{ predicate: usual_sense, target: term:overnight }] }
  - { id: term:overnight, type: Term, label: Overnight stay, relations: [{ predicate: sense_of, target: term:admission }] }
  - { id: term:arrival, type: Term, label: Any arrival, relations: [{ predicate: sense_of, target: term:admission }] }
  - { id: report:beds, type: Report, relations: [{ predicate: tallies, target: term:overnight }] }
  - { id: report:door, type: Report, relations: [{ predicate: tallies, target: term:arrival }] }
"#,
    );
    let graph = built(Graph::builder().source(hospital));
    let answer = context(&graph, &["term:admission", "report:beds", "report:door"]);
    assert_eq!(answer.meanings[0].chosen.as_deref(), Some("term:overnight"));
    assert!(answer.mixed_meanings[0].contains("report:door → term:arrival"), "{:?}", answer.mixed_meanings);
}

#[test]
fn a_reader_is_not_told_of_a_meaning_they_may_not_see() {
    let secret = "entities:\n  - { id: concept:whale, type: BusinessConcept, definition: Pays over a million., properties: { 'onto:scope': board }, relations: [{ predicate: meaning_of, target: concept:customer }] }\n";
    let graph = built(with(vec![shared(), text("board", Layer::Repository, secret)]).meaning(WORD, "concept:whale"));
    assert_eq!(graph.meanings().unwrap()[0].chosen.as_deref(), Some("concept:whale"));
    let reader = graph.for_reader(Grants::default());
    let seen = format!(
        "{}{}{}{}{}",
        serde_json::to_string(&reader.meanings().unwrap()).unwrap(),
        serde_json::to_string(&entity(&reader, WORD)).unwrap(),
        serde_json::to_string(&context(&reader, &[WORD])).unwrap(),
        reader.digest(&DigestOptions::default()).unwrap(),
        reader.wiki_pages().unwrap().into_values().collect::<String>(),
    );
    assert!(!seen.contains("whale") && !seen.contains("million"), "{seen}");
    assert!(reader.meanings().unwrap()[0].why.contains("do not guess"));
}

/// A repository with its own pack, over a central one.
fn repository(own_layer: &str) -> (tempfile::TempDir, Graph) {
    let dir = tempfile::tempdir().unwrap();
    let vocabulary = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/data-modelling").canonicalize().unwrap();
    let config = format!(
        "[[source]]\nid = \"vocabulary\"\nlayer = \"central\"\nkind = \"pack\"\npath = {:?}\n\n[[source]]\nid = \"repo\"\nlayer = \"{own_layer}\"\nkind = \"pack\"\npath = \".ontology\"\n\n[proposals]\ntarget = \"repo\"\n",
        vocabulary.to_string_lossy()
    );
    std::fs::write(dir.path().join("teialo.toml"), config).unwrap();
    std::fs::create_dir(dir.path().join(".ontology")).unwrap();
    std::fs::write(dir.path().join(".ontology/meanings-we-know.yaml"), MEANINGS).unwrap();
    let graph = Graph::new(Workspace::load(dir.path()).unwrap(), MemoryStore::new());
    graph.sync(&Default::default()).unwrap();
    (dir, graph)
}

#[test]
fn a_team_chooses_in_its_own_pack_and_can_go_back() {
    let (dir, graph) = repository("repository");
    let chosen = || graph.meanings().unwrap()[0].chosen.clone();
    assert_eq!(chosen(), None);
    let file = graph.choose_meaning(WORD, Some("concept:subscriber")).unwrap();
    assert_eq!(chosen().as_deref(), Some("concept:subscriber"), "at once, without a sync");
    assert!(std::fs::read_to_string(&file).unwrap().contains("concept:customer: concept:subscriber"));
    // It is a setting, not a fact.
    let before = entity(&graph, WORD).facts;
    graph.sync(&Default::default()).unwrap();
    assert_eq!(before, entity(&graph, WORD).facts);

    for (word, meaning, says) in [(WORD, "concept:order", "is not a meaning of"), ("concept:order", "concept:buyer", "has no meanings to choose from")] {
        let error = graph.choose_meaning(word, Some(meaning)).unwrap_err().to_string();
        assert!(error.contains(says), "{error}");
    }
    graph.choose_meaning(WORD, None).unwrap();
    assert_eq!(chosen(), None);
    assert!(graph.choose_meaning(WORD, None).unwrap_err().to_string().contains("has not chosen"));
    // One that a person wrote in another file is theirs to take out.
    std::fs::write(dir.path().join(".ontology/ours.yaml"), "meanings: { concept:customer: concept:buyer }\n").unwrap();
    assert_eq!(chosen().as_deref(), Some("concept:buyer"));
    let refused = || graph.choose_meaning(WORD, None).unwrap_err().to_string().contains("another file of the pack");
    assert!(refused());
    // Nor does taking out one over it look like going back to the default.
    graph.choose_meaning(WORD, Some("concept:subscriber")).unwrap();
    assert!(refused());
    assert_eq!(chosen().as_deref(), Some("concept:subscriber"), "a refusal changes nothing");
}

#[test]
fn a_default_can_be_proposed_or_added_only_to_the_central_pack() {
    let request = || ProposalRequest {
        subject: WORD.into(),
        predicate: "default_meaning".into(),
        object: Object::Entity("concept:buyer".into()),
        qualifiers: Default::default(),
        valid: Default::default(),
        rationale: "The data team said so".into(),
        evidence: Vec::new(),
    };
    let row = [NewFact { thing: WORD.into(), kind: None, says: "default meaning".into(), value: "concept:buyer".into() }];
    let (_dir, team) = repository("repository");
    let error = team.propose(request()).unwrap_err().to_string();
    assert!(error.contains("only the central pack can do"), "{error}");
    assert!(team.plan_facts(&row).unwrap().problems[0].message.contains("teialo meanings use"));

    let (_dir, central) = repository("central");
    let digest = central.propose(request()).unwrap().digest;
    assert!(central.plan_facts(&row).unwrap().problems.is_empty());
    assert_eq!(central.meanings().unwrap()[0].chosen, None, "a proposal is not a fact");
    central.accept_proposal(&digest, "Ada").unwrap();
    assert_eq!(central.meanings().unwrap()[0].chosen.as_deref(), Some("concept:buyer"));
}

#[test]
fn a_meaning_holds_for_its_time() {
    let mut old = Claim::relation("concept:lead", "meaning_of", WORD);
    old.valid.until = Some("2020-01-01".into());
    let graph = built(with(vec![shared()]).claims("old", Layer::Repository, Authority::Reviewed, vec![old]));
    assert_eq!(graph.meanings().unwrap()[0].meanings.len(), 3);
    let then = graph.entity(EntityRequest { id: WORD.into(), as_of: Some("2019-06-01".into()), ..Default::default() }).unwrap();
    assert_eq!(then.meanings[0].meanings.len(), 4);

    // So does what a meaning says, and the word's name.
    let dated = |id: &str, predicate: &str, value: &str, from: &str, until: Option<&str>| {
        let mut claim = Claim::literal(id, predicate, value);
        claim.valid.from = Some(from.into());
        claim.valid.until = until.map(str::to_string);
        claim
    };
    let claims = vec![
        Claim::relation("concept:lead", "meaning_of", "concept:contact"),
        dated("concept:lead", "onto:definition", "Asked for a quote.", "2018-01-01", Some("2020-01-01")),
        dated("concept:lead", "onto:definition", "Asked for a call.", "2020-01-01", None),
        dated("concept:contact", "onto:label", "Prospect", "2018-01-01", Some("2020-01-01")),
        dated("concept:contact", "onto:label", "Contact", "2020-01-01", None),
    ];
    let graph = built(with(vec![]).claims("crm", Layer::Repository, Authority::Reviewed, claims));
    let at = |as_of: Option<&str>| {
        let word = graph.entity(EntityRequest { id: "concept:contact".into(), as_of: as_of.map(Into::into), ..Default::default() }).unwrap().meanings.remove(0);
        format!("{} {}", word.word, word.meanings[0])
    };
    let (then, now) = (at(Some("2019-06-01")), at(None));
    assert!(then.contains("Prospect") && then.contains("a quote") && !then.contains("a call"), "{then}");
    assert!(now.contains("\"Contact\"") && now.contains("a call") && !now.contains("a quote"), "{now}");
}
