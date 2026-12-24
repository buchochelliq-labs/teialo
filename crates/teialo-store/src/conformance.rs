//! The checks every [`Store`] backend must pass.
//!
//! A backend's own tests call [`run`] with a function that opens an empty
//! store:
//!
//! ```
//! use teialo_store::{MemoryStore, conformance};
//!
//! conformance::run(&|| Box::new(MemoryStore::new()));
//! ```
//!
//! Search is checked by what it finds and how it ranks, never by exact scores.

use teialo_core::{Authority, Claim, Layer, Provenance, Record, vocab};

use crate::{Completeness, ProposalStatus, SourceState, Store, StoredProposal};

/// Opens an empty store.
pub type Open<'a> = &'a dyn Fn() -> Box<dyn Store>;

type Check = (&'static str, fn(Open));

/// Run every check, each on stores of its own. Panics at the first that fails,
/// after printing its name.
pub fn run(open: Open) {
    let checks: &[Check] = &[
        ("an empty store answers", empty),
        ("generations are replaced per source", generations),
        ("a refused generation changes nothing", refused_generation),
        ("repeated claims are kept once", repeated_claims),
        ("a validity that is not a date is refused", unreadable_dates),
        ("records keep every field", round_trip),
        ("records come in the order stored", record_order),
        ("relationships are found from both ends", relationships),
        ("edges merge sources and keep qualifiers apart", edges),
        ("edges_at gives only what holds", edges_at),
        ("neighbors are bounded", neighbors),
        ("search finds ids, labels, aliases and definitions", search),
        ("search ranks columns last", search_columns),
        ("search follows the current generation", search_generations),
        ("search ignores proposals", search_proposed),
        ("search treats query syntax as text", search_syntax),
        ("proposals keep their first version and status", proposals),
    ];
    for (name, check) in checks {
        eprintln!("store conformance: {name}");
        check(open);
    }
}

fn state(id: &str, records: usize) -> SourceState {
    SourceState {
        source_id: id.into(),
        kind: "test".into(),
        layer: Layer::Central,
        version: Some("v1".into()),
        synced_at: "2025-01-01T00:00:00Z".into(),
        record_count: records,
    }
}

fn record(claim: Claim, source: &str) -> Record {
    Record { claim, provenance: Provenance::new(source, Layer::Central, Authority::Declared) }
}

fn put(store: &mut dyn Store, source: &str, claims: Vec<Claim>) {
    let records: Vec<Record> = claims.into_iter().map(|c| record(c, source)).collect();
    store.replace_source(&state(source, records.len()), &records).unwrap();
}

fn label(id: &str, text: &str) -> Claim {
    Claim::literal(id, vocab::LABEL, text)
}

fn found(store: &dyn Store, query: &str) -> Vec<String> {
    store.search(query, 10).unwrap().into_iter().map(|hit| hit.id).collect()
}

/// Customers place orders, which contain lines, which reference products.
fn sample(open: Open) -> Box<dyn Store> {
    let mut store = open();
    let claims = vec![
        label("concept:customer", "Customer"),
        Claim::literal("concept:customer", vocab::ALIAS, "account holder"),
        label("concept:order_line", "Order line"),
        Claim::literal("concept:order_line", vocab::DEFINITION, "One product and its quantity"),
        Claim::relation("concept:customer", "places", "concept:order"),
        Claim::relation("concept:order", "contains", "concept:order_line"),
        Claim::relation("concept:order_line", "references", "concept:product"),
        Claim::relation("concept:order", "contains", "concept:order"),
    ];
    put(&mut store, "core", claims);
    store
}

fn empty(open: Open) {
    let mut store = open();
    assert!(store.sources().unwrap().is_empty());
    assert!(store.subjects().unwrap().is_empty());
    assert!(store.records_about("x").unwrap().is_empty());
    assert!(store.search("x", 10).unwrap().is_empty());
    assert!(store.edges_of("x").unwrap().is_empty());
    assert_eq!(store.neighbors("x", 2, 10).unwrap().completeness, Completeness::CompleteWithinDepth);
    assert!(store.proposals(None).unwrap().is_empty());
    store.remove_source("x").unwrap();
}

fn generations(open: Open) {
    let mut store = open();
    put(&mut store, "zeta", vec![label("a", "A"), label("b", "B")]);
    put(&mut store, "core", vec![label("a", "A")]);
    assert_eq!(store.sources().unwrap(), [state("core", 1), state("zeta", 2)], "by id");

    // Replacing one source leaves the other's records alone.
    let next = SourceState { version: None, synced_at: "2025-02-01T00:00:00Z".into(), ..state("zeta", 1) };
    store.replace_source(&next, &[record(label("c", "C"), "zeta")]).unwrap();
    assert_eq!(store.subjects().unwrap(), ["a", "c"]);
    assert_eq!(store.records_about("a").unwrap(), [record(label("a", "A"), "core")]);
    assert_eq!(store.sources().unwrap(), [state("core", 1), next]);
    assert!(store.entity_exists("c").unwrap() && !store.entity_exists("b").unwrap());

    store.remove_source("core").unwrap();
    assert_eq!(store.subjects().unwrap(), ["c"]);
    assert_eq!(store.sources().unwrap().len(), 1);

    // A source may have nothing to say, and is still a source.
    put(&mut store, "zeta", Vec::new());
    assert!(store.subjects().unwrap().is_empty());
    assert_eq!(store.sources().unwrap().len(), 1);
}

fn refused_generation(open: Open) {
    let mut store = sample(open);
    let before = (store.sources().unwrap(), store.subjects().unwrap());
    // The first record is fine; the second claims to come from another source.
    let records = [record(label("x", "X"), "core"), record(label("y", "Y"), "other")];
    assert!(store.replace_source(&state("core", 2), &records).is_err());
    let mut other_layer = record(label("x", "X"), "core");
    other_layer.provenance.layer = Layer::Local;
    assert!(store.replace_source(&state("core", 1), &[other_layer]).is_err());
    assert_eq!((store.sources().unwrap(), store.subjects().unwrap()), before);
    assert_eq!(found(&*store, "customer")[0], "concept:customer");
}

fn repeated_claims(open: Open) {
    let mut store = open();
    let mut again = record(label("a", "A"), "core");
    again.provenance.locator = Some("elsewhere".into());
    store.replace_source(&state("core", 2), &[record(label("a", "A"), "core"), again]).unwrap();
    assert_eq!(store.records_about("a").unwrap(), [record(label("a", "A"), "core")], "the first is kept");
    assert_eq!(store.sources().unwrap()[0].record_count, 2, "the state is stored as given");
    // The same claim however it is written; it keeps the first spelling.
    let size = |value: serde_json::Value| Claim::literal("a", "size", value);
    put(&mut store, "core", vec![size(1.0.into()), size(1.into()), size(2.into())]);
    let kept: Vec<Claim> = store.records_about("a").unwrap().into_iter().map(|r| r.claim).collect();
    assert_eq!(kept, [size(1.0.into()), size(2.into())]);
}

fn unreadable_dates(open: Open) {
    let mut store = open();
    put(&mut store, "core", vec![label("a", "A")]);
    let mut claim = label("a", "B");
    claim.valid.until = Some("next year".into());
    let error = store.replace_source(&state("core", 1), &[record(claim, "core")]).unwrap_err().to_string();
    assert!(error.contains("next year"), "{error}");
    assert_eq!(store.records_about("a").unwrap(), [record(label("a", "A"), "core")], "the previous generation is still there");
}

fn round_trip(open: Open) {
    let mut store = open();
    let mut claim = Claim::relation("orders", "references", "customers");
    claim.qualifiers.insert("from_columns".into(), serde_json::json!(["customer_id", { "nested": 1 }]));
    claim.valid.from = Some("2020-01-01".into());
    claim.valid.until = Some("2030-01-01".into());
    let mut full = record(claim, "core");
    full.provenance.locator = Some("models/orders.yml#L3".into());
    full.provenance.source_version = Some("abc".into());
    full.provenance.retrieved_at = Some("2025-01-01T00:00:00Z".into());
    full.provenance.rationale = Some("ação \u{1F600} \"quoted\"\n".into());
    store.replace_source(&state("core", 1), std::slice::from_ref(&full)).unwrap();
    assert_eq!(store.records_about("orders").unwrap(), std::slice::from_ref(&full));
    assert_eq!(store.records_with_predicate("references").unwrap(), std::slice::from_ref(&full));
    assert_eq!(store.relationships_of("customers").unwrap(), [full]);
}

fn record_order(open: Open) {
    let mut store = open();
    let sources = |store: &dyn Store| -> Vec<String> { store.records_about("a").unwrap().into_iter().map(|r| r.provenance.source_id).collect() };
    put(&mut store, "one", vec![label("a", "z"), label("a", "y")]);
    put(&mut store, "two", vec![label("a", "x")]);
    assert_eq!(sources(&store), ["one", "one", "two"]);
    let texts: Vec<String> = store.records_with_predicate(vocab::LABEL).unwrap().iter().filter_map(|r| r.claim.object.as_text().map(str::to_string)).collect();
    assert_eq!(texts, ["z", "y", "x"], "within a source, as given");
    put(&mut store, "one", vec![label("a", "z")]);
    assert_eq!(sources(&store), ["two", "one"], "the source replaced last comes last");
}

fn relationships(open: Open) {
    let store = sample(open);
    let of = |node: &str| -> Vec<String> {
        store
            .relationships_of(node)
            .unwrap()
            .into_iter()
            .map(|r| format!("{} {} {}", r.claim.subject, r.claim.predicate, r.claim.object.entity().unwrap()))
            .collect()
    };
    assert_eq!(of("concept:product"), ["concept:order_line references concept:product"]);
    let order = ["concept:customer places concept:order", "concept:order contains concept:order_line", "concept:order contains concept:order"];
    assert_eq!(of("concept:order"), order, "a self-reference is given once");
    // An entity that is only ever an object has no records of its own.
    assert!(!store.entity_exists("concept:product").unwrap());
}

fn edges(open: Open) {
    let mut store = open();
    let key = |column: &str| {
        let mut claim = Claim::relation("orders", "references", "customers");
        claim.qualifiers.insert("from_columns".into(), serde_json::json!([column]));
        claim
    };
    put(&mut store, "core", vec![key("billing_id"), key("shipping_id"), label("orders", "Orders")]);
    put(&mut store, "repo", vec![key("billing_id")]);
    let mut proposed = record(key("other_id"), "ideas");
    proposed.provenance.authority = Authority::Proposed;
    store.replace_source(&state("ideas", 1), &[proposed]).unwrap();

    let edges = store.edges_of("customers").unwrap();
    let sources: Vec<Vec<&str>> = edges.iter().map(|e| e.sources.iter().map(|p| p.source_id.as_str()).collect()).collect();
    assert_eq!(sources, [vec!["core", "repo"], vec!["core"]], "two keys are two edges, and a proposal is none: {edges:?}");
    assert_eq!(edges[0].qualifiers["from_columns"], serde_json::json!(["billing_id"]));
    assert_eq!(store.neighbors("orders", 1, 10).unwrap().edges, edges);

    // Qualifiers are compared by what they say.
    let weighted = |weight: serde_json::Value| {
        let mut claim = Claim::relation("a", "near", "b");
        claim.qualifiers.insert("weight".into(), weight);
        claim
    };
    put(&mut store, "core", vec![weighted(1.into())]);
    put(&mut store, "repo", vec![weighted(1.0.into())]);
    let edges = store.edges_of("a").unwrap();
    assert_eq!((edges.len(), edges[0].sources.len()), (1, 2), "{edges:?}");
}

fn edges_at(open: Open) {
    let mut store = open();
    let relation = |target: &str, from: Option<&str>, until: Option<&str>| {
        let mut claim = Claim::relation("order", "billed_to", target);
        claim.valid.from = from.map(str::to_string);
        claim.valid.until = until.map(str::to_string);
        claim
    };
    let ended = Some("2020-01-01");
    put(&mut store, "repo", vec![relation("invoice", None, ended), relation("ledger", Some("2030-01-01"), None), relation("account", None, ended)]);
    // Another source still asserts the relationship to the account.
    put(&mut store, "core", vec![relation("account", None, None)]);

    assert_eq!(store.edges_of("order").unwrap().len(), 3);
    let now = store.edges_at("order", "2025-01-01T00:00:00Z").unwrap();
    assert_eq!(now.iter().map(|e| e.object.as_str()).collect::<Vec<_>>(), ["account"]);
    assert_eq!(now[0].sources.iter().map(|p| p.source_id.as_str()).collect::<Vec<_>>(), ["core"], "an ended statement is not cited");
    // In both directions, and as of an earlier instant.
    assert!(store.edges_at("invoice", "2025-01-01T00:00:00Z").unwrap().is_empty());
    assert_eq!(store.edges_at("invoice", "2019-01-01T00:00:00Z").unwrap().len(), 1);
}

fn neighbors(open: Open) {
    let store = sample(open);
    let one = store.neighbors("concept:order", 1, 100).unwrap();
    assert_eq!(one.completeness, Completeness::CompleteWithinDepth);
    assert_eq!(one.edges.len(), 3, "customer to order, order to order_line, and the self-reference");
    let three = store.neighbors("concept:customer", 3, 100).unwrap();
    assert!(three.edges.iter().any(|e| e.object == "concept:product"));
    let capped = store.neighbors("concept:customer", 3, 2).unwrap();
    assert_eq!((capped.completeness, capped.edges.len()), (Completeness::Truncated, 2));
}

fn search(open: Open) {
    let mut store = sample(open);
    for (query, expected) in [
        ("customer", "concept:customer"),
        ("CUSTOMER", "concept:customer"),
        ("account holder", "concept:customer"),
        ("order_line", "concept:order_line"),
        ("quantity", "concept:order_line"),
        ("quant", "concept:order_line"),
        ("customers", "concept:customer"),
    ] {
        assert_eq!(found(&*store, query).first().map(String::as_str), Some(expected), "{query}");
    }
    assert!(found(&*store, "   ").is_empty());
    assert!(found(&*store, "zebra").is_empty());
    // Entities with every term, or, when there are none, with any of them.
    assert_eq!(found(&*store, "order quantity"), ["concept:order_line"]);
    assert_eq!(found(&*store, "customer zebra"), ["concept:customer"]);
    assert_eq!(store.search("concept", 2).unwrap().len(), 2, "the limit holds");

    // Accents do not matter, and the best match has the higher score.
    put(&mut store, "pt", vec![label("concept:receita", "Definição de receita"), label("concept:other", "Receita e muitas outras palavras sem importância")]);
    assert_eq!(found(&*store, "definicao"), ["concept:receita"]);
    let hits = store.search("receita", 10).unwrap();
    assert_eq!(hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), ["concept:receita", "concept:other"]);
    assert!(hits[0].score > hits[1].score && hits[1].score > 0.0, "{hits:?}");
}

fn search_columns(open: Open) {
    let mut store = open();
    let mut claims = vec![label("model.shop.order_events", "order_events")];
    claims.extend(["order_id", "order_date", "order_status", "order_total"].map(|column| label(&format!("model.shop.orders#{column}"), column)));
    put(&mut store, "dbt", claims);
    assert_eq!(store.search("order", 3).unwrap()[0].id, "model.shop.order_events");
    // Columns are still found when nothing else matches.
    assert_eq!(found(&*store, "order_total")[0], "model.shop.orders#order_total");
}

fn search_generations(open: Open) {
    let mut store = sample(open);
    put(&mut store, "core", vec![label("concept:customer", "Client")]);
    assert_eq!(found(&*store, "client"), ["concept:customer"]);
    assert!(found(&*store, "holder").is_empty(), "the old alias is gone");
    store.remove_source("core").unwrap();
    assert!(found(&*store, "client").is_empty());
}

fn search_proposed(open: Open) {
    let mut store = open();
    let mut proposed = record(label("concept:x", "Unreviewed"), "ideas");
    proposed.provenance.authority = Authority::Proposed;
    store.replace_source(&state("ideas", 1), &[proposed]).unwrap();
    assert!(found(&*store, "unreviewed").is_empty());
}

fn search_syntax(open: Open) {
    let store = sample(open);
    for query in ["\"", "customer\"", "customer AND", "NOT customer", "id_text: customer", "customer*", "(customer", "^customer", "';--"] {
        store.search(query, 10).unwrap_or_else(|e| panic!("{query}: {e}"));
    }
    assert_eq!(found(&*store, "\"customer*"), ["concept:customer"]);
}

fn proposals(open: Open) {
    let store = open();
    let proposal = |digest: &str, created_at: &str, x: i64| StoredProposal {
        digest: digest.into(),
        status: ProposalStatus::Pending,
        created_at: created_at.into(),
        payload: serde_json::json!({ "x": x }),
    };
    store.put_proposal(&proposal("b", "2025-01-02", 1)).unwrap();
    store.put_proposal(&proposal("c", "2025-01-01", 1)).unwrap();
    store.put_proposal(&proposal("a", "2025-01-02", 1)).unwrap();
    let digests = |status| -> Vec<String> { store.proposals(status).unwrap().into_iter().map(|p| p.digest).collect() };
    assert_eq!(digests(None), ["c", "a", "b"], "oldest first, then by digest");

    store.set_proposal_status("a", ProposalStatus::Accepted).unwrap();
    // Proposing the same thing again neither reopens nor changes it.
    store.put_proposal(&proposal("a", "2025-01-03", 2)).unwrap();
    let stored = store.proposal("a").unwrap().unwrap();
    assert_eq!(stored, StoredProposal { status: ProposalStatus::Accepted, ..proposal("a", "2025-01-02", 1) });
    assert_eq!(digests(Some(ProposalStatus::Pending)), ["c", "b"]);
    assert_eq!(digests(Some(ProposalStatus::Accepted)), ["a"]);

    assert!(store.proposal("missing").unwrap().is_none());
    assert!(store.set_proposal_status("missing", ProposalStatus::Rejected).is_err());
}
