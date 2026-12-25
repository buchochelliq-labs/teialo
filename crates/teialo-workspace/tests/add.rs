//! Adding facts in plain words, and arranging pages, in a workspace directory.

use std::fs;

use teialo_core::{Object, vocab};
use teialo_store::MemoryStore;
use teialo_workspace::digest::DigestOptions;
use teialo_workspace::graph::{Graph, NewFact, SearchRequest};
use teialo_workspace::{Workspace, layouts};

const PACK: &str = r#"
types:
  - { id: BusinessConcept, label: Business term }
  - { id: Team, label: Team }
predicates:
  - { id: grain, label: one row is, cardinality: one }
  - { id: owned_by, label: owned by, range: Team, definition: Who owns it. }
entities:
  - { id: concept:customer, type: BusinessConcept, label: Customer, aliases: [client], properties: { grain: one row per account } }
  - { id: team:finance, type: Team, label: Finance }
  - { id: concept:a, label: Twin }
  - { id: concept:b, label: Twin }
"#;

fn workspace() -> (tempfile::TempDir, Graph) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("teialo.toml"), "[[source]]\nid = \"repo\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \".ontology\"\n").unwrap();
    fs::create_dir(dir.path().join(".ontology")).unwrap();
    fs::write(dir.path().join(".ontology/pack.yaml"), PACK).unwrap();
    let graph = Graph::new(Workspace::load(dir.path()).unwrap(), MemoryStore::new());
    graph.sync(&Default::default()).unwrap();
    (dir, graph)
}

fn row(thing: &str, says: &str, value: &str) -> NewFact {
    NewFact { thing: thing.into(), kind: None, says: says.into(), value: value.into() }
}

fn of_kind(kind: &str, fact: NewFact) -> NewFact {
    NewFact { kind: Some(kind.into()), ..fact }
}

fn text(graph: &Graph, id: &str, predicate: &str) -> Option<String> {
    graph.view(id, None).unwrap()?.text(predicate).map(str::to_string)
}

#[test]
fn a_new_kind_of_thing_and_new_predicates_need_no_schema() {
    let (dir, graph) = workspace();
    let rows = [
        of_kind("Refund policy", row("EU refunds", "Applies to", "Orders under 30 days old")),
        row("EU refunds", "owned by", "finance"),
        row("eu  REFUNDS", "definition", "What we pay back in the EU."),
    ];
    let plan = graph.plan_facts(&rows).unwrap();
    assert!(plan.problems.is_empty(), "{:?}", plan.problems);
    assert!(!dir.path().join(".ontology/added.yaml").exists(), "planning writes nothing");
    assert_eq!(
        (plan.facts[0].thing.as_str(), plan.facts[0].new_thing, plan.facts[0].new_kind, plan.facts[0].new_predicate),
        ("refund-policy:eu-refunds", true, true, true)
    );

    graph.add_facts(&rows, "Ada").unwrap();
    let id = "refund-policy:eu-refunds";
    assert_eq!(text(&graph, id, "applies_to").as_deref(), Some("Orders under 30 days old"));
    assert_eq!(text(&graph, id, vocab::DEFINITION).as_deref(), Some("What we pay back in the EU."));
    let view = graph.view(id, None).unwrap().unwrap();
    assert_eq!(view.entities("owned_by"), ["team:finance"], "a name becomes a link");
    assert_eq!(view.entities(vocab::TYPE), ["RefundPolicy"]);
    assert_eq!(view.property("applies_to").unwrap().values[0].sources[0].attributed_to.as_deref(), Some("Ada"));
    assert_eq!(text(&graph, "RefundPolicy", vocab::LABEL).as_deref(), Some("Refund policy"));
    let hits = graph.search(SearchRequest { query: "refunds".into(), ..Default::default() }).unwrap().hits;
    assert!(hits.iter().any(|h| h.id == id));
    assert!(graph.digest(&DigestOptions::default()).unwrap().contains("Orders under 30 days old"));
}

#[test]
fn a_hundred_facts_go_in_at_once() {
    let (_dir, graph) = workspace();
    let rows: Vec<_> = (0..100)
        .map(|n| of_kind(if n % 2 == 0 { "Metric" } else { "Report" }, row(&format!("Item {n}"), ["unit", "sent on", "read by"][n % 3], &format!("value {n}"))))
        .collect();
    assert_eq!(graph.add_facts(&rows, "Ada").unwrap().new_facts(), 100);
    assert_eq!(text(&graph, "metric:item-98", "read_by").as_deref(), Some("value 98"));
    assert_eq!(text(&graph, "report:item-1", "sent_on").as_deref(), Some("value 1"));
}

#[test]
fn names_find_what_the_graph_has() {
    let (_dir, graph) = workspace();
    let plan = graph.plan_facts(&[row("client", "One row is", "one row per person"), row("concept:customer", "grain", "one row per account")]).unwrap();
    assert_eq!((plan.facts[0].thing.as_str(), plan.facts[0].predicate.as_str()), ("concept:customer", "grain"));
    assert_eq!(plan.facts[0].disagrees_with, ["one row per account [repo reviewed]"]);
    assert!(plan.facts[1].already_said);
    // Ids follow the ones things of that kind already have.
    let plan = graph.plan_facts(&[of_kind("business term", row("Order", "grain", "x"))]).unwrap();
    assert_eq!((plan.facts[0].thing.as_str(), plan.facts[0].kind.as_deref(), plan.facts[0].new_kind), ("concept:order", Some("BusinessConcept"), false));
    // A new predicate is offered the declared one it resembles.
    assert_eq!(
        graph.plan_facts(&[row("Customer", "owner", "Finance")]).unwrap().facts[0].similar.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        Vec::<&str>::new()
    );
    assert_eq!(graph.plan_facts(&[row("Customer", "is owned", "Finance")]).unwrap().facts[0].similar[0].id, "owned_by");
}

#[test]
fn a_bad_row_stops_them_all_and_is_named() {
    let (dir, graph) = workspace();
    let rows = [
        row("Customer", "note", "fine"),
        row("Customer", "", "no predicate"),
        row("Twin", "note", "which one?"),
        row("Customer", "owned by", "Nobody Known"),
        of_kind("Team", row("Customer", "note", "wrong kind")),
        row("Customer", "onto:scope", "secret"),
        row("…", "note", "x"),
    ];
    let plan = graph.plan_facts(&rows).unwrap();
    assert_eq!(plan.problems.iter().map(|p| p.row).collect::<Vec<_>>(), [2, 3, 4, 5, 6, 7], "{:?}", plan.problems);
    let error = graph.add_facts(&rows, "Ada").unwrap_err();
    assert_eq!(error.code(), "invalid_request");
    assert!(error.to_string().starts_with("row 2 ") && error.to_string().contains("5 more"), "{error}");
    assert!(!dir.path().join(".ontology/added.yaml").exists());
    // Another row can add the thing that is linked to.
    let rows = [row("Customer", "owned by", "Sales"), of_kind("Team", row("Sales", "note", "new"))];
    assert_eq!(graph.plan_facts(&rows).unwrap().facts[0].object, Object::Entity("team:sales".into()));
}

#[test]
fn both_values_are_kept_and_shown_as_a_disagreement() {
    let (_dir, graph) = workspace();
    graph.add_facts(&[row("Customer", "grain", "one row per person")], "Ada").unwrap();
    let view = graph.view("concept:customer", None).unwrap().unwrap();
    assert_eq!(view.property("grain").unwrap().conflict.as_ref().unwrap().candidates.len(), 2);
    // Several values of something new are not a disagreement.
    graph.add_facts(&[row("Customer", "seen in", "the shop"), row("Customer", "seen in", "the app")], "Ada").unwrap();
    let view = graph.view("concept:customer", None).unwrap().unwrap();
    assert_eq!(view.property("seen_in").unwrap().values.len(), 2);
}

#[test]
fn an_added_fact_can_be_taken_back_and_others_cannot() {
    let (dir, graph) = workspace();
    graph.add_facts(&[of_kind("Policy", row("Refunds", "limit", "30 days"))], "Ada").unwrap();
    graph.remove_fact("policy:refunds", "limit", &Object::Literal("30 days".into())).unwrap();
    assert!(graph.view("policy:refunds", None).unwrap().is_none(), "nothing is left of it");
    assert!(graph.remove_fact("concept:customer", "grain", &Object::Literal("one row per account".into())).is_err());
    assert_eq!(fs::read_to_string(dir.path().join(".ontology/pack.yaml")).unwrap(), PACK);
}

#[test]
fn a_pack_that_no_longer_syncs_leaves_everything_as_it_was() {
    let (dir, graph) = workspace();
    graph.add_facts(&[row("Customer", "note", "first")], "Ada").unwrap();
    let added = dir.path().join(".ontology/added.yaml");
    let before = fs::read_to_string(&added).unwrap();
    fs::write(dir.path().join(".ontology/broken.yaml"), "entities: [").unwrap();
    let error = graph.add_facts(&[row("Customer", "remark", "second")], "Ada").unwrap_err();
    assert!(error.to_string().contains("broken.yaml") && error.to_string().contains("Nothing was changed"), "{error}");
    assert_eq!(fs::read_to_string(&added).unwrap(), before);
    assert_eq!(text(&graph, "concept:customer", "note").as_deref(), Some("first"));
}

#[test]
fn a_layout_is_the_teams_own_and_never_a_fact() {
    let (dir, graph) = workspace();
    let digest = graph.digest(&DigestOptions::default()).unwrap();
    let layout: layouts::Layout = serde_json::from_value(serde_json::json!({
        "type": "BusinessConcept", "sections": [{"title": "Grain first", "show": ["grain"], "as": "cards"}], "sources": false
    }))
    .unwrap();
    layouts::save(graph.workspace(), layout.clone()).unwrap();
    assert_eq!(layouts::load(graph.workspace()).unwrap()["BusinessConcept"], layout);
    let before = graph.status().unwrap().sources[0].record_count;
    graph.sync(&Default::default()).unwrap();
    assert_eq!(graph.status().unwrap().sources[0].record_count, before);
    assert_eq!(graph.digest(&DigestOptions::default()).unwrap(), digest);
    layouts::reset(graph.workspace(), "BusinessConcept").unwrap();
    assert!(layouts::load(graph.workspace()).unwrap().is_empty());
    // A mistake in one written by hand is found at sync.
    fs::write(dir.path().join(".ontology/layouts.yaml"), "layouts: [{ type: BusinessConcept, sections: [{ title: ' ', show: [] }] }]").unwrap();
    assert!(serde_json::to_string(&graph.sync(&Default::default()).unwrap()).unwrap().contains("needs a title"));
}

#[test]
fn going_back_to_the_standard_page_leaves_what_agents_get_alone() {
    let (_dir, graph) = workspace();
    let digest = graph.digest(&DigestOptions::default()).unwrap();
    let layout = serde_json::from_value(serde_json::json!({ "type": "Team", "sections": [{ "title": "Notes", "show": ["note"] }] })).unwrap();
    layouts::save(graph.workspace(), layout).unwrap();
    layouts::reset(graph.workspace(), "Team").unwrap();
    graph.sync(&Default::default()).unwrap();
    assert_eq!(graph.digest(&DigestOptions::default()).unwrap(), digest);
}

#[test]
fn the_standard_page_replaces_a_layout_written_in_another_file() {
    let (dir, graph) = workspace();
    fs::write(dir.path().join(".ontology/pages.yaml"), "layouts: [{ type: Team, sections: [{ title: Notes, show: [note] }] }]").unwrap();
    assert!(layouts::load(graph.workspace()).unwrap().contains_key("Team"));
    layouts::reset(graph.workspace(), "Team").unwrap();
    assert!(layouts::load(graph.workspace()).unwrap().is_empty());
}

#[test]
fn a_fact_that_holds_only_sometimes_is_not_the_plain_fact() {
    let (dir, graph) = workspace();
    fs::write(
        dir.path().join(".ontology/some.yaml"),
        "claims:\n  - { subject: concept:customer, predicate: seen_in, object: { literal: the shop }, qualifiers: { region: EU } }\n  - { subject: concept:customer, predicate: sold_in, object: { literal: the shop }, valid: { from: 2020-01-01 } }\n",
    )
    .unwrap();
    graph.sync(&Default::default()).unwrap();
    let rows = [row("Customer", "seen_in", "the shop"), row("Customer", "sold_in", "the shop")];
    let plan = graph.add_facts(&rows, "Ada").unwrap();
    assert_eq!(plan.new_facts(), 2);
    // The page will show each pair as a disagreement, so the preview says so.
    assert_eq!(plan.facts[0].disagrees_with, ["the shop (region: EU) [repo reviewed]"]);
    assert_eq!(plan.facts[1].disagrees_with, ["the shop from 2020-01-01 [repo reviewed]"]);
    assert_eq!(graph.plan_facts(&rows).unwrap().new_facts(), 0, "now both are there");
}

fn layout(value: serde_json::Value) -> layouts::Layout {
    serde_json::from_value(value).unwrap()
}

#[test]
fn a_type_no_pack_describes_has_its_own_section_in_the_wiki() {
    let (_dir, graph) = workspace();
    let rows = [of_kind("Refund policy", row("EU refunds", "limit", "30 days")), of_kind("Other", row("Odd one", "note", "x"))];
    graph.add_facts(&rows, "Ada").unwrap();
    let pages = graph.wiki_pages().unwrap();
    let home = &pages["README.md"];
    assert!(pages.contains_key("refund-policy/refund-policy-eu-refunds.md"), "{:?}", pages.keys());
    assert!(home.contains("- [Refund policy](refund-policy/_index.md): 1\n"), "{home}");
    // `Other` is still the place for what has no type, under its own folder.
    assert!(home.contains("- [Other](other-2/_index.md): 1\n") && home.contains("- [Other](other/_index.md): 2\n"), "{home}");
}

#[test]
fn the_wiki_follows_the_teams_layout() {
    let (dir, graph) = workspace();
    let rows = [
        row("Customer", "sold in", "shop | app"),
        row("Customer", "known problem", "Two systems"),
        row("Customer", "owned by", "Finance"),
        row("Customer", "note", "n"),
        row("Customer", "remark", "r"),
    ];
    graph.add_facts(&rows, "Ada").unwrap();
    let page = |graph: &Graph| graph.wiki_pages().unwrap().into_iter().find(|(path, _)| path.ends_with("concept-customer.md")).unwrap().1;
    let standard = page(&graph);
    let arrange = |sources: bool| {
        layouts::save(
            graph.workspace(),
            layout(serde_json::json!({ "type": "BusinessConcept", "sources": sources, "sections": [
                { "title": "Read this first", "show": ["known_problem"], "as": "cards" },
                { "title": "Where", "show": ["sold_in", "owned_by"], "as": "table" },
                { "title": "Rows", "show": ["grain"], "as": "list" },
                { "title": "Nothing here", "show": ["no_such"] }
            ]})),
        )
        .unwrap();
    };
    arrange(false);
    let arranged = page(&graph);
    for part in [
        "## Read this first\n\n> **Known problem**\\\n> Two systems\\\n> _(reviewed)_\n",
        "## Where\n\n| What it says | Value | How sure |\n|---|---|---|\n",
        "| Owned by | [Finance](",
        "| Sold in | shop \\| app | reviewed |\n",
        "## Rows\n\n- One row is: one row per account _(reviewed)_\n",
        "3 more facts are not in the team's layout for this page.",
    ] {
        assert!(arranged.contains(part), "{part}\n---\n{arranged}");
    }
    assert!(!arranged.contains("Nothing here") && !arranged.contains("## Agreed"), "{arranged}");
    arrange(true);
    assert!(page(&graph).contains("| Who says so | How sure |") && page(&graph).contains("repo by Ada · `added.yaml#"), "{}", page(&graph));

    // The other pages and what agents get are as before, and so is this one
    // when the layout goes.
    layouts::reset(graph.workspace(), "BusinessConcept").unwrap();
    assert_eq!(page(&graph), standard);

    // A layout cannot hide a disagreement.
    arrange(false);
    fs::write(dir.path().join(".ontology/more.yaml"), "claims: [{ subject: concept:customer, predicate: grain, object: { literal: one row per person } }]")
        .unwrap();
    graph.sync(&Default::default()).unwrap();
    assert!(page(&graph).contains("## Sources disagree") && page(&graph).contains("one row per person"), "{}", page(&graph));
}
