//! A pack says what its types are for (#7): the code knows no domain.
//!
//! The example pack for a system's architecture shares no type with the
//! data-modelling pack, and gets sections, what comes with every answer and
//! a lifecycle from its own `behaviours`. The data-modelling pack's own
//! answers are compared with the original implementation's in
//! `teialo-testkit/tests/golden.rs`.

use std::path::Path;

use teialo_core::{Authority, Claim, Layer, Source, vocab};
use teialo_workspace::digest::{DigestOptions, DigestStyle};
use teialo_workspace::graph::{ContextRequest, EntityRequest, Graph, IssueScope, OverviewRequest, SearchRequest};
use teialo_workspace::pack::PackSource;

fn pack(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs").join(name)
}

/// The example pack for a system's architecture, as a host's graph.
fn architecture() -> Graph {
    let graph = Graph::builder().source(PackSource::new("architecture", Layer::Central, pack("software-architecture"))).build().unwrap();
    graph.sync(&Default::default()).unwrap();
    graph
}

fn entity(graph: &Graph, id: &str) -> teialo_workspace::graph::EntityResponse {
    graph.entity(EntityRequest { id: id.into(), ..Default::default() }).unwrap()
}

fn headings(text: &str) -> Vec<&str> {
    text.lines().filter_map(|line| line.strip_prefix("## ")).collect()
}

#[test]
fn a_pack_with_no_data_modelling_types_gets_its_own_sections() {
    let graph = architecture();
    let digest = graph.digest(&DigestOptions::default()).unwrap();
    // What is open first, then what always applies, the others as the pack
    // orders them, and parts last.
    assert_eq!(headings(&digest), ["Risks", "Architecture decisions", "Glossary", "Services", "Endpoints"], "{digest}");
    let index = graph.digest(&DigestOptions { style: DigestStyle::Index, ..Default::default() }).unwrap();
    assert_eq!(headings(&index), ["Open risks", "Rules: architecture decisions", "Glossary", "Services"], "{index}");

    let pages = graph.wiki_pages().unwrap();
    let readme = &pages["README.md"];
    let listed: Vec<&str> = readme.lines().filter(|line| line.starts_with("- [")).collect();
    assert_eq!(
        listed,
        [
            "- [Glossary](glossary/_index.md): 1",
            "- [Services](services/_index.md): 3",
            "- [Architecture decisions](decisions/_index.md): 3",
            "- [Risks](risks/_index.md): 2"
        ],
        "{readme}"
    );
    // A part has no page: it is on its entity's page, under the pack's title.
    assert!(pages.keys().all(|path| !path.contains("place_order")), "{:?}", pages.keys());
    let checkout = &pages["services/service-checkout.md"];
    assert!(checkout.contains("## Endpoints\n\n- `place_order`\n  - definition: Creates an order"), "{checkout}");

    // Nothing of the data-modelling pack's is in any of it.
    let everything = format!("{digest}{index}{}", pages.values().cloned().collect::<String>());
    for word in ["Known issue", "known issue", "Standards", "Concepts", "Models and other assets", "Columns", "dbt", "## Other"] {
        assert!(!everything.contains(word), "`{word}` is the data-modelling pack's");
    }
}

#[test]
fn what_is_always_on_comes_with_every_answer() {
    let graph = architecture();
    // adr:0011 binds every service; adr:0004 is superseded by it, and
    // adr:0015 applies to the ledger alone, which is how it is reached.
    let with_every_answer = [
        "adr:0011 \"Calls that change state carry an idempotency key\": Every call that changes state carries an idempotency key, and the callee stores it for a day, so a retry is safe. [architecture declared]",
    ];
    assert_eq!(entity(&graph, "service:checkout").team_standards, with_every_answer);
    let context = graph.context(ContextRequest { ids: vec!["service:ledger".into()], ..Default::default() }).unwrap();
    assert_eq!(context.team_standards, with_every_answer);
    assert!(context.relationships.iter().any(|r| r.starts_with("adr:0015 applies_to → service:ledger")), "{:?}", context.relationships);
    // It is not repeated on its own entity.
    assert!(entity(&graph, "adr:0011").team_standards.is_empty());
}

#[test]
fn what_has_a_lifecycle_is_listed_while_it_is_open() {
    let graph = architecture();
    let open = "risk:single-region Payments runs in one region (open, since 2026-03-01, review by 2026-09-01) threatens service:payments: \
                A regional outage stops every payment. Mitigation: Queue orders as unpaid and charge them when the region is back. [architecture declared]";
    assert_eq!(entity(&graph, "service:payments").known_issues, [open]);
    // A mitigated risk is over: it is listed only when asked for.
    assert!(entity(&graph, "service:checkout").known_issues.is_empty());
    // An answer about checkout reaches payments, so it carries its open risk;
    // checkout's own mitigated one only when asked for.
    let context = |known_issues| graph.context(ContextRequest { ids: vec!["service:checkout".into()], known_issues, ..Default::default() }).unwrap();
    assert_eq!(context(None).known_issues, [open]);
    let mitigated = "risk:tls-expiry Certificates were renewed by hand (mitigated) threatens service:checkout: An expired certificate took checkout down. [architecture declared]";
    assert_eq!(context(Some(IssueScope::All)).known_issues, [open, mitigated]);
    // The digest and a service's page say what is open, under the pack's title.
    let digest = graph.digest(&DigestOptions::default()).unwrap();
    assert!(digest.contains(&format!("## Risks\n\n- {open}\n")) && !digest.contains("risk:tls-expiry"), "{digest}");
    assert!(graph.digest(&DigestOptions { fixed_issues: true, ..Default::default() }).unwrap().contains("risk:tls-expiry"));
    let pages = graph.wiki_pages().unwrap();
    assert!(pages["services/service-payments.md"].contains("## Open risks\n\n- [Payments runs in one region](../risks/risk-single-region.md)"));
    assert!(!pages["services/service-checkout.md"].contains("Open risks"));
    // The relationship to what is threatened is not a path between services.
    assert!(!pages["services/service-payments.md"].contains(") threatens _("));
}

#[test]
fn the_overview_and_a_search_hit_follow_the_pack() {
    let graph = architecture();
    let overview = graph.overview(OverviewRequest::default()).unwrap();
    assert_eq!(overview.concepts, ["term:idempotency \"Idempotency\" (1 link); also called: idempotent, safe to retry; represented by: service:payments"]);
    assert_eq!(overview.standards.len(), 3, "{:?}", overview.standards);
    // `tier` is marked for summaries; a risk's state is shown, so a
    // mitigated one is not read as open.
    let summary = |query: &str, id: &str| {
        let hits = graph.search(SearchRequest { query: query.into(), ..Default::default() }).unwrap().hits;
        hits.into_iter().find(|hit| hit.id == id).unwrap_or_else(|| panic!("no hit for {id}")).summary.unwrap()
    };
    assert_eq!(summary("payments", "service:payments"), "Charges and refunds cards through the payment provider.; tier: 1");
    assert_eq!(summary("certificates", "risk:tls-expiry"), "An expired certificate took checkout down.; status: mitigated");
}

#[test]
fn without_behaviours_nothing_is_assumed() {
    // The words the code once knew mean nothing when no pack gives them a behaviour.
    let claims = vec![
        Claim::relation("standard:naming", vocab::TYPE, "ModellingStandard"),
        Claim::literal("standard:naming", vocab::DEFINITION, "Models are named by layer."),
        Claim::relation("issue:late", vocab::TYPE, "KnownIssue"),
        Claim::relation("issue:late", "affects", "model.shop.orders"),
        Claim::relation("model.shop.orders", vocab::TYPE, "DataAsset"),
        Claim::literal("model.shop.orders", "grain", "one row per order"),
    ];
    let graph = Graph::builder().claims("repo", Layer::Repository, Authority::Reviewed, claims.clone()).build().unwrap();
    graph.sync(&Default::default()).unwrap();
    let orders = entity(&graph, "model.shop.orders");
    assert!(orders.known_issues.is_empty() && orders.team_standards.is_empty(), "{orders:?}");
    assert_eq!(headings(&graph.digest(&DigestOptions::default()).unwrap()), ["Other"]);
    let pages = graph.wiki_pages().unwrap();
    // Each type has a section of its own, and none means more than its name.
    let folders: std::collections::BTreeSet<&str> = pages.keys().filter_map(|path| path.split_once('/')).map(|(folder, _)| folder).collect();
    assert_eq!(folders.into_iter().collect::<Vec<_>>(), ["data-asset", "known-issue", "modelling-standard"]);
    assert!(!pages["data-asset/model.shop.orders.md"].contains("## Open"));

    // A host says what they are for with claims of its own, no pack needed.
    let behaviour = |t: &str, value: serde_json::Value| Claim::literal(t, vocab::BEHAVIOUR, value);
    let stated = vec![
        behaviour("ModellingStandard", serde_json::json!({"section": "Rules", "always_on": {}})),
        behaviour("KnownIssue", serde_json::json!({"section": "Defects", "lifecycle": {"targets": "affects"}})),
        behaviour("DataAsset", serde_json::json!({"section": "Tables", "order": 5})),
        // Not of the documented shape: it is not used.
        behaviour("Misspelt", serde_json::json!({"sektion": "Nowhere"})),
    ];
    let graph = Graph::builder()
        .claims("repo", Layer::Repository, Authority::Reviewed, claims)
        .claims("host", Layer::Central, Authority::Declared, stated)
        .build()
        .unwrap();
    graph.sync(&Default::default()).unwrap();
    let orders = entity(&graph, "model.shop.orders");
    assert_eq!(orders.known_issues, ["issue:late (open) affects model.shop.orders"]);
    assert_eq!(orders.team_standards, ["standard:naming: Models are named by layer. [repo reviewed]"]);
    let digest = graph.digest(&DigestOptions::default()).unwrap();
    assert_eq!(headings(&digest), ["Defects", "Rules", "Tables"], "types are not entities to list: {digest}");
    let pages = graph.wiki_pages().unwrap();
    assert!(pages.contains_key("tables/model.shop.orders.md") && pages.contains_key("defects/issue-late.md"), "{:?}", pages.keys());
    assert!(pages.keys().all(|path| !path.starts_with("other/")), "{:?}", pages.keys());
}

#[test]
fn a_pack_that_states_a_behaviour_wrongly_is_refused() {
    let load = |behaviours: &str| {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("schema.yaml"), behaviours).unwrap();
        PackSource::new("team", Layer::Repository, dir.path()).fetch(None).map(|page| page.records.len()).map_err(|e| e.to_string())
    };
    assert_eq!(load("behaviours:\n  - section: Risks\n    types: [Risk, Incident]\n    lifecycle: { targets: threatens }\n"), Ok(2));
    let no_types = load("behaviours:\n  - section: Risks\n").unwrap_err();
    assert!(no_types.contains("a behaviour needs `types`"), "{no_types}");
    let unknown = load("behaviours:\n  - section: Risks\n    types: [Risk]\n    colour: red\n").unwrap_err();
    assert!(unknown.contains("behaviour for Risk") && unknown.contains("colour"), "{unknown}");
}

#[test]
fn the_data_modelling_pack_states_every_behaviour_the_code_once_had() {
    let graph = Graph::builder().source(PackSource::new("central", Layer::Central, pack("data-modelling"))).build().unwrap();
    graph.sync(&Default::default()).unwrap();
    let digest = graph.digest(&DigestOptions::default()).unwrap();
    assert_eq!(headings(&digest), ["Standards and decisions", "Concepts"], "{digest}");
    let naming = entity(&graph, "concept:order").team_standards;
    assert!(naming.len() == 1 && naming[0].starts_with("standard:model-naming \"Model naming\": Models are named"), "{naming:?}");
    let pages = graph.wiki_pages().unwrap();
    assert!(pages.contains_key("concepts/concept-order.md") && pages.contains_key("standards/standard-model-naming.md"), "{:?}", pages.keys());
}

#[test]
fn what_a_source_states_about_behaviours_is_resolved_and_kept_inside_the_wiki() {
    let behaviour = |t: &str, value: serde_json::Value| Claim::literal(t, vocab::BEHAVIOUR, value);
    let central = vec![
        // Two lifecycles on one relationship, each with its own closed states.
        behaviour("Risk", serde_json::json!({"section": "Risks", "order": 1, "lifecycle": {"targets": "affects", "closed": ["mitigated"]}})),
        behaviour(
            "Incident",
            serde_json::json!({"section": "Incidents", "order": 2, "dir": "../../outside", "lifecycle": {"targets": "affects", "closed": ["resolved"]}}),
        ),
        Claim::literal("tier", vocab::SUMMARY, true),
        Claim::literal("owner", vocab::SUMMARY, true),
        Claim::relation("incident:outage", vocab::TYPE, "Incident"),
        Claim::literal("incident:outage", "status", "resolved"),
        Claim::relation("incident:outage", "affects", "service:shop"),
        Claim::relation("incident:slow", vocab::TYPE, "Incident"),
        Claim::relation("incident:slow", "affects", "service:shop"),
        Claim::relation("risk:one-region", vocab::TYPE, "Risk"),
        Claim::relation("risk:one-region", "affects", "service:shop"),
        Claim::literal("service:shop", vocab::DEFINITION, "Sells things."),
        Claim::literal("service:shop", "tier", "1"),
        Claim::literal("service:shop", "owner", "storefront"),
    ];
    // The team's own source says `owner` is not for summaries, and it wins.
    let repo = vec![Claim::literal("owner", vocab::SUMMARY, false)];
    let graph = Graph::builder()
        .claims("repo", Layer::Repository, Authority::Reviewed, repo)
        .claims("central", Layer::Central, Authority::Declared, central)
        .priority(["repo", "central"])
        .build()
        .unwrap();
    graph.sync(&Default::default()).unwrap();

    // A resolved incident is closed by its own lifecycle, not open by the risks'.
    assert_eq!(entity(&graph, "service:shop").known_issues, ["risk:one-region (open) affects service:shop", "incident:slow (open) affects service:shop"]);
    let hits = graph.search(SearchRequest { query: "sells".into(), ..Default::default() }).unwrap().hits;
    assert_eq!(hits[0].summary.as_deref(), Some("Sells things.; tier: 1"));
    // The folder a claim names is a name inside the wiki.
    let pages = graph.wiki_pages().unwrap();
    assert!(pages.contains_key("outside/incident-slow.md"), "{:?}", pages.keys());
    assert!(pages.keys().all(|path| !path.contains("..") && !path.starts_with('/')), "{:?}", pages.keys());
}
