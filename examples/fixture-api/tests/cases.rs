//! What another project's tests look like with the test kit as their only
//! dependency: no files but the pack, no database, no async runtime.

use teialo_testkit::{Authority, Claim, ContextRequest, Graph, GraphFixture, Layer, Validity, assert_snapshot, graph};

const PACK: &str = include_str!("../legal-case.yaml");

/// The code under test: what a clerk is told about a matter.
fn briefing(graph: &Graph, matter: &str) -> Vec<String> {
    let context = graph.context(ContextRequest { ids: vec![matter.to_string()], ..Default::default() }).unwrap();
    context.known_issues.into_iter().chain(context.team_standards).collect()
}

fn acme_v_globex() -> GraphFixture {
    graph()
        .is_a("matter:acme-v-globex", "Matter")
        .label("matter:acme-v-globex", "Acme v. Globex")
        .fact("matter:acme-v-globex", "court", "Chancery Division")
        .link("matter:acme-v-globex", "client", "party:acme")
        .link("matter:acme-v-globex", "opponent", "party:globex")
        .is_a("party:acme", "Party")
        .label("party:acme", "Acme Ltd")
        .is_a("party:globex", "Party")
        .label("party:globex", "Globex plc")
        .is_a("doc:particulars", "Document")
        .label("doc:particulars", "Particulars of claim")
        .link("doc:particulars", "in_bundle_of", "matter:acme-v-globex")
        .is_a("direction:pagination", "PracticeDirection")
        .definition("direction:pagination", "A bundle is paginated continuously, front to back.")
        .is_a("deadline:disclosure", "Deadline")
        .label("deadline:disclosure", "Standard disclosure")
        .fact("deadline:disclosure", "falls_on", "2025-02-14")
        .link("deadline:disclosure", "binds", "matter:acme-v-globex")
        .is_a("deadline:acknowledgment", "Deadline")
        .fact("deadline:acknowledgment", "status", "met")
        .link("deadline:acknowledgment", "binds", "matter:acme-v-globex")
        .pack("legal-case", Layer::Central, PACK)
        .build()
}

#[test]
fn a_briefing_has_what_is_open_and_the_directions() {
    let cases = acme_v_globex();
    assert_eq!(
        briefing(&cases, "matter:acme-v-globex"),
        [
            "deadline:disclosure Standard disclosure (open, falls on 2025-02-14) binds matter:acme-v-globex [team reviewed]",
            "direction:pagination: A bundle is paginated continuously, front to back. [team reviewed]",
        ]
    );
}

#[test]
fn a_fact_is_read_in_a_line() {
    let cases = acme_v_globex();
    assert_eq!(cases.label("party:globex").as_deref(), Some("Globex plc"));
    assert_eq!(cases.value("matter:acme-v-globex", "client"), Some("party:acme".into()));
    assert_eq!(cases.value("matter:acme-v-globex", "judge"), None);
}

#[test]
fn what_the_firm_agreed_wins_over_the_courts_list() {
    let cases = graph()
        .source("firm", Layer::Repository, Authority::Reviewed)
        .fact("matter:acme-v-globex", "court", "Chancery Division")
        .source("court-list", Layer::Central, Authority::Declared)
        .fact("matter:acme-v-globex", "court", "King's Bench Division")
        .build();
    assert_eq!(cases.value("matter:acme-v-globex", "court"), Some("Chancery Division".into()));
    // Both are kept, and the answer says which source said what.
    let shown = cases.show_entity("matter:acme-v-globex");
    assert!(shown.contains("King's Bench Division") && shown.contains("court-list"), "{shown}");
}

#[test]
fn a_fact_holds_for_its_time() {
    let instructed = |now| {
        let mut claim = Claim::relation("matter:acme-v-globex", "counsel", "party:old-chambers");
        claim.valid = Validity { from: None, until: Some("2024-06-30T00:00:00Z".into()) };
        graph().claim(claim).link("matter:acme-v-globex", "counsel", "party:new-chambers").now(now).build().values("matter:acme-v-globex", "counsel")
    };
    assert_eq!(instructed("2024-03-01T00:00:00Z").len(), 2);
    assert_eq!(instructed("2025-01-01T00:00:00Z"), ["party:new-chambers"]);
}

#[test]
fn the_answers_are_kept_as_snapshots() {
    let cases = acme_v_globex();
    assert_snapshot!("matter", cases.show_entity("matter:acme-v-globex"));
    assert_snapshot!("context", cases.show_context(&["matter:acme-v-globex", "party:globex"]));
    assert_snapshot!("digest", cases.show_digest());
    assert_snapshot!("wiki-matter", cases.show_wiki_page("matters/matter-acme-v-globex.md"));
    assert_snapshot!("wiki", cases.show_wiki());
}

#[test]
fn a_graph_built_twice_answers_the_same() {
    let (one, two) = (acme_v_globex(), acme_v_globex());
    assert_eq!(one.show_overview(), two.show_overview());
    assert_eq!(one.show_search("disclosure"), two.show_search("disclosure"));
    // The status has each source's version and the time of its sync: fixed, too.
    assert_eq!(format!("{:?}", one.status().unwrap()), format!("{:?}", two.status().unwrap()));
}

#[test]
fn a_pack_that_is_wrong_is_refused_with_the_reason() {
    let refused = graph().pack("legal-case", Layer::Central, "behaviours:\n  - section: Matters\n").try_build().err().expect("refused");
    assert!(refused.to_string().contains("a behaviour needs `types`"), "{refused}");
}
