//! What a reader may not see reaches them through no question (#36).
//!
//! The proof is a comparison: what a reader is told, through every question,
//! is what a graph that never held the hidden facts says. Every hidden text
//! also starts with SECRET, and every scope's name with `object:`, `field:` or
//! `audience:`, so a leak can be named.

use teialo_core::{Authority, Claim, Layer, vocab};
use teialo_store::MemoryStore;
use teialo_workspace::digest::{DigestOptions, DigestStyle};
use teialo_workspace::graph::{
    ContextRequest, Detail, EntityRequest, Grants, Graph, Include, IssueScope, OverviewRequest, PathRequest, ProposalRequest, SearchRequest,
};
use teialo_workspace::{SyncOutcome, Workspace};

fn scoped(mut claim: Claim, scope: serde_json::Value) -> Claim {
    claim.qualifiers.insert(vocab::SCOPE.into(), scope);
    claim
}

fn crm() -> Vec<Claim> {
    vec![
        Claim::relation("concept:account", vocab::TYPE, "BusinessConcept"),
        Claim::literal("concept:account", vocab::LABEL, "Account"),
        Claim::literal("concept:account", vocab::DEFINITION, "A company we sell to."),
        // One fact of a visible entity, for those who may read the field.
        scoped(Claim::literal("concept:account", "discount_rule", "SECRET gold accounts get 20% off"), "field:account.discount".into()),
        scoped(Claim::literal("concept:account", vocab::ALIAS, "SECRET whale"), serde_json::json!(["field:account.discount", "audience:sales"])),
        // A scope nobody can make sense of opens nothing.
        scoped(Claim::literal("concept:account", "margin", "SECRET 41%"), 42.into()),
        scoped(Claim::relation("concept:account", "priced_by", "concept:pricing"), "field:account.discount".into()),
        Claim::literal("concept:pricing", vocab::LABEL, "Pricing"),
        Claim::relation("concept:contact", vocab::TYPE, "BusinessConcept"),
        Claim::literal("concept:contact", vocab::LABEL, "Contact"),
        Claim::relation("concept:contact", "works_at", "concept:account"),
        // A whole entity, with a part, for those who may see the object.
        Claim::literal("concept:salary", vocab::SCOPE, "object:salary"),
        Claim::relation("concept:salary", vocab::TYPE, "BusinessConcept"),
        Claim::literal("concept:salary", vocab::LABEL, "SECRET Salary"),
        Claim::literal("concept:salary", vocab::DEFINITION, "SECRET what a contact is paid each month."),
        Claim::literal("concept:salary#amount", vocab::LABEL, "SECRET amount"),
        Claim::relation("concept:salary", "paid_in", "concept:region"),
        Claim::literal("concept:region", vocab::LABEL, "Region"),
        // A standard that binds every model, for one audience.
        Claim::literal("standard:bonus", vocab::SCOPE, "audience:finance"),
        Claim::relation("standard:bonus", vocab::TYPE, "ModellingStandard"),
        Claim::literal("standard:bonus", vocab::LABEL, "SECRET bonus rule"),
        Claim::literal("standard:bonus", vocab::DEFINITION, "SECRET bonuses are booked in the month they are paid."),
    ]
}

/// Another source's facts about the hidden entity carry no scope of their own.
fn rules() -> Vec<Claim> {
    vec![
        Claim::relation("concept:contact", "earns", "concept:salary"),
        Claim::literal("concept:salary", "grain", "SECRET one row per contact and month"),
        Claim::relation("concept:contact", "reads", "concept:salary#amount"),
    ]
}

fn graph() -> Graph {
    graph_of(|_| true)
}

/// The graph with only the claims `keep` lets through.
fn graph_of(keep: impl Fn(&Claim) -> bool) -> Graph {
    let graph = Graph::builder()
        .claims("crm", Layer::Repository, Authority::Declared, crm().into_iter().filter(&keep))
        .claims("rules", Layer::Repository, Authority::Reviewed, rules().into_iter().filter(&keep))
        .build()
        .unwrap();
    for report in graph.sync(&Default::default()).unwrap() {
        assert!(matches!(report.outcome, SyncOutcome::Synced { .. }), "{report:?}");
    }
    graph
}

/// Everything a graph says, through every question, as one text.
fn everything(graph: &Graph) -> String {
    let json = |value: &dyn erased::Json| value.json();
    let mut out = Vec::new();
    for query in ["secret", "salary", "whale", "discount", "bonus", "account", "amount", "contact month"] {
        out.push(json(&graph.search(SearchRequest { query: query.into(), limit: Some(50), ..Default::default() }).unwrap()));
    }
    let ids = ["concept:account", "concept:contact", "concept:salary", "concept:salary#amount", "concept:region", "concept:pricing", "standard:bonus"];
    for id in ids {
        for (detail, include) in [(Detail::Compact, Include::Team), (Detail::Full, Include::All), (Detail::Compact, Include::All)] {
            let request = EntityRequest { id: id.into(), detail: Some(detail), include: Some(include), ..Default::default() };
            out.push(json(&graph.entity(request).unwrap()));
        }
        out.push(json(&graph.view(id, None).unwrap()));
        out.push(json(&graph.neighbors(id, 3, 100).unwrap()));
        for to in ids {
            out.push(json(&graph.path(PathRequest { from: id.into(), to: to.into(), max_hops: Some(6) }).unwrap()));
        }
    }
    out.push(json(
        &graph
            .context(ContextRequest {
                ids: ids.iter().map(|id| id.to_string()).collect(),
                terms: vec!["salary".into(), "secret".into(), "bonus".into()],
                depth: Some(3),
                max_chars: Some(20_000),
                include: Some(Include::All),
                known_issues: Some(IssueScope::All),
                ..Default::default()
            })
            .unwrap(),
    ));
    out.push(json(&graph.context(ContextRequest { terms: vec!["contact".into()], ..Default::default() }).unwrap()));
    out.push(json(&graph.overview(OverviewRequest { max_chars: Some(20_000) }).unwrap()));
    out.push(json(&graph.status().unwrap()));
    out.push(graph.digest(&DigestOptions::default()).unwrap());
    out.push(
        graph
            .digest(&DigestOptions { fixed_issues: true, style: DigestStyle::Index, expand_for: Some("salary bonus secret".into()), ..DigestOptions::index() })
            .unwrap(),
    );
    out.push(json(&graph.wiki_pages().unwrap()));
    out.push(format!("{:?}", graph.pending_proposals().unwrap()));
    // The store a host reads directly is the reader's too.
    out.push(
        graph
            .read(|_, store| {
                let mut all = Vec::new();
                for subject in store.subjects()? {
                    all.push(serde_json::to_string(&store.records_about(&subject)?)?);
                    all.push(serde_json::to_string(&store.relationships_of(&subject)?)?);
                }
                all.push(serde_json::to_string(&store.records_with_predicate(vocab::SCOPE)?)?);
                Ok(all.join("\n"))
            })
            .unwrap(),
    );
    without_versions_and_times(&out.join("\n"))
}

/// A source's version is a hash of all it holds, and each sync has its time:
/// both differ between two graphs that say the same.
fn without_versions_and_times(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let hex = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()).len();
        let time = rest.as_bytes();
        if hex >= 12 {
            out.push_str("<version>");
            rest = &rest[hex..];
        } else if time.len() > 19 && time[..4].iter().all(u8::is_ascii_digit) && time[4] == b'-' && time[10] == b'T' && time[13] == b':' {
            out.push_str("<time>");
            rest = rest[19..].trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == 'Z');
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

mod erased {
    /// Anything the graph answers with, as JSON.
    pub trait Json {
        fn json(&self) -> String;
    }

    impl<T: serde::Serialize> Json for T {
        fn json(&self) -> String {
            serde_json::to_string(self).unwrap()
        }
    }
}

const SCOPE_NAMES: [&str; 4] = ["object:", "field:", "audience:", vocab::SCOPE];

#[test]
fn nothing_outside_the_readers_scope_is_in_any_answer() {
    let graph = graph();
    let whole = everything(&graph);
    for secret in ["SECRET gold", "SECRET whale", "SECRET 41%", "SECRET Salary", "SECRET amount", "SECRET bonus rule", "concept:salary", "object:salary"] {
        assert!(whole.contains(secret), "the whole graph should say `{secret}`");
    }
    assert_eq!(graph.withheld().unwrap(), 0);

    let member = graph.for_reader(Grants::new(["field:account.name"]));
    let seen = everything(&member);
    // The same graph, had the sources never stated what this reader may not see.
    let hides = |id: &str| id.starts_with("concept:salary") || id == "standard:bonus";
    let public = graph_of(|claim| {
        !hides(&claim.subject) && !claim.object.entity().is_some_and(hides) && !claim.qualifiers.contains_key(vocab::SCOPE) && claim.predicate != vocab::SCOPE
    });
    let expected = everything(&public);
    for (line, (told, public)) in seen.lines().zip(expected.lines()).enumerate() {
        assert_eq!(told, public, "answer {line} differs from a graph without the hidden facts");
    }
    assert_eq!(seen.lines().count(), expected.lines().count());
    for hidden in ["SECRET ", "whale", "priced_by"].into_iter().chain(SCOPE_NAMES) {
        let at = seen.find(hidden).map(|at| &seen[at.saturating_sub(120)..(at + 120).min(seen.len())]);
        assert!(at.is_none(), "`{hidden}` reached a reader who may not see it: …{}…", at.unwrap_or_default());
    }
    // What is for everyone is still there, and the answer says how much is not.
    assert!(seen.contains("A company we sell to.") && seen.contains("concept:contact works_at → concept:account"));
    assert_eq!(member.withheld().unwrap(), 17);
    let status = member.status().unwrap();
    assert_eq!(status.sources.iter().map(|s| (s.source_id.as_str(), s.record_count)).collect::<Vec<_>>(), [("crm", 8), ("rules", 0)]);
}

#[test]
fn a_reader_sees_what_their_scopes_open_and_never_a_scopes_name() {
    let graph = graph();
    let sales = everything(&graph.for_reader(Grants::new(["field:account.discount", "audience:sales"])));
    assert!(
        sales.contains("SECRET gold accounts get 20% off") && sales.contains("SECRET whale") && sales.contains("concept:account priced_by → concept:pricing")
    );
    assert!(!sales.contains("SECRET Salary") && !sales.contains("SECRET bonus") && !sales.contains("SECRET 41%"));

    // A fact that names two scopes needs both.
    let discount = everything(&graph.for_reader(Grants::new(["field:account.discount"])));
    assert!(discount.contains("SECRET gold") && !discount.contains("SECRET whale"));

    let hr = graph.for_reader(Grants::new(["object:salary"]));
    let seen = everything(&hr);
    for shown in [
        "SECRET Salary",
        "SECRET amount",
        "SECRET one row per contact and month",
        "concept:contact earns → concept:salary",
        "concept:salary paid_in → concept:region",
    ] {
        assert!(seen.contains(shown), "`{shown}` should reach a reader who holds its scope");
    }
    assert!(!seen.contains("SECRET bonus") && !seen.contains("SECRET gold"));
    // The salary is the only link between a contact and a region.
    let path = |graph: &Graph| graph.path(PathRequest { from: "concept:contact".into(), to: "concept:region".into(), max_hops: None }).unwrap();
    assert_eq!(path(&hr).paths[0].hops, 2);
    assert!(!path(&graph.for_reader(Grants::default())).found);

    // Whatever a reader holds, the scopes themselves are not told.
    let everyone = |scope: &[String]| !scope.is_empty();
    let all = everything(&graph.for_reader(everyone));
    assert!(all.contains("SECRET bonus rule") && all.contains("SECRET Salary"));
    for name in SCOPE_NAMES {
        assert!(!sales.contains(name) && !seen.contains(name) && !all.contains(name), "a reader was told the scope `{name}`");
    }
    // Nobody can be given what a malformed scope was meant to close.
    assert!(!all.contains("SECRET 41%"));
}

#[test]
fn the_host_decides_what_holding_a_scope_means() {
    // Here a fact is for any of the audiences it names.
    let finance = |scope: &[String]| scope.iter().any(|name| name == "audience:finance" || name == "audience:sales");
    let seen = everything(&graph().for_reader(finance));
    assert!(seen.contains("SECRET bonus rule") && seen.contains("SECRET whale"));
    assert!(!seen.contains("SECRET Salary") && !seen.contains("SECRET gold"));
}

#[test]
fn a_readers_graph_follows_the_syncs_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("teialo.toml"), "[[source]]\nid = \"repo\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \".ontology\"\n").unwrap();
    std::fs::create_dir(dir.path().join(".ontology")).unwrap();
    let pack = |yaml: &str| std::fs::write(dir.path().join(".ontology/facts.yaml"), yaml).unwrap();
    pack("entities:\n  - id: concept:account\n    label: Account\n");
    let graph = Graph::new(Workspace::load(dir.path()).unwrap(), MemoryStore::new());
    graph.sync(&Default::default()).unwrap();
    let member = graph.for_reader(Grants::default());
    assert!(member.view("concept:account", None).unwrap().is_some());

    // A pack states scopes too; the reader made before the sync follows it.
    pack(
        "entities:\n  - id: concept:account\n    label: Account\n  - id: concept:salary\n    label: SECRET Salary\n    properties: { 'onto:scope': 'object:salary' }\n\
         claims:\n  - subject: concept:account\n    predicate: margin\n    object: { literal: SECRET 41% }\n    qualifiers: { 'onto:scope': [field:account.margin] }\n",
    );
    graph.sync(&Default::default()).unwrap();
    assert!(everything(&graph).contains("SECRET 41%"));
    assert!(!everything(&member).contains("SECRET "));
    assert_eq!(member.withheld().unwrap(), 3);

    // A proposal about what the reader may not see is not shown to them.
    let propose = |subject: &str| {
        let request =
            serde_json::json!({"subject": subject, "predicate": "grain", "object": {"literal": "SECRET one row"}, "rationale": "The analyst said so."});
        graph.propose(serde_json::from_value::<ProposalRequest>(request).unwrap()).unwrap().digest
    };
    let (hidden, shown) = (propose("concept:salary"), propose("concept:account"));
    let pending: Vec<String> = member.pending_proposals().unwrap().into_iter().map(|p| p.digest).collect();
    assert_eq!(pending, std::slice::from_ref(&shown));
    assert_eq!(graph.pending_proposals().unwrap().len(), 2);

    // Nor is a proposal that would set a scope, and one for a scope the
    // reader holds is shown without the scope's name.
    let propose = |predicate: &str, qualifiers: serde_json::Value| {
        let request = serde_json::json!({
            "subject": "concept:account", "predicate": predicate, "object": {"literal": "audience:board"}, "qualifiers": qualifiers, "rationale": "The analyst said so."
        });
        graph.propose(serde_json::from_value::<ProposalRequest>(request).unwrap()).unwrap().digest
    };
    let restricting = propose(vocab::SCOPE, serde_json::json!({}));
    let for_margin = propose("owner", serde_json::json!({"onto:scope": "field:account.margin", "since": "2026"}));
    let reader = graph.for_reader(Grants::new(["field:account.margin"]));
    let told = format!("{:?}{}", reader.pending_proposals().unwrap(), serde_json::to_string(&reader.view("concept:account", None).unwrap()).unwrap());
    assert!(told.contains(&for_margin) && told.contains("since") && told.contains("SECRET 41%"), "{told}");
    assert!(!told.contains(&restricting) && !told.contains("field:") && !told.contains(vocab::SCOPE), "{told}");
    assert!(!format!("{:?}", member.pending_proposals().unwrap()).contains(&for_margin));
    for digest in [&restricting, &for_margin] {
        graph.reject_proposal(digest).unwrap();
    }

    // The reader's graph reads; the graph it came from syncs and decides.
    let refused = |error: teialo_workspace::GraphError| assert_eq!((error.code(), error.to_string().contains("only reads")), ("config", true));
    refused(member.sync(&Default::default()).unwrap_err());
    refused(member.reject_proposal(&hidden).unwrap_err());
    refused(member.accept_proposal(&shown, "Ada").unwrap_err());
    let request = serde_json::json!({"subject": "concept:account", "predicate": "grain", "object": {"literal": "x"}, "rationale": "y"});
    refused(member.propose(serde_json::from_value(request).unwrap()).unwrap_err());
    assert_eq!(graph.pending_proposals().unwrap().len(), 2);
}

/// Syncs and readers at once: when the last sync is done, every reader's
/// graph shows what it left, never an earlier state marked as current.
#[test]
fn a_reader_asking_during_a_sync_is_not_left_with_what_was_there_before() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use teialo_core::{Page, Provenance, Record, Source, SourceError, SourceInfo};

    /// Open at even syncs, restricted at odd ones.
    struct Flipping(Arc<AtomicUsize>);
    impl Source for Flipping {
        fn info(&self) -> SourceInfo {
            SourceInfo { id: "crm".into(), kind: "host".into(), layer: Layer::Repository }
        }
        fn fetch(&self, _cursor: Option<&str>) -> Result<Page, SourceError> {
            let mut claims = vec![Claim::literal("concept:salary", vocab::LABEL, "SECRET Salary")];
            if self.0.fetch_add(1, Ordering::SeqCst) % 2 == 1 {
                claims.push(Claim::literal("concept:salary", vocab::SCOPE, "object:salary"));
            }
            let provenance = Provenance::new("crm", Layer::Repository, Authority::Declared);
            Ok(Page { records: claims.into_iter().map(|claim| Record { claim, provenance: provenance.clone() }).collect(), ..Page::default() })
        }
    }

    let graph = Arc::new(Graph::builder().source(Flipping(Arc::default())).build().unwrap());
    graph.sync(&Default::default()).unwrap();
    for _ in 0..200 {
        let member = Arc::new(graph.for_reader(Grants::default()));
        let done = Arc::new(AtomicBool::new(false));
        let asking = std::thread::spawn({
            let (member, done) = (member.clone(), done.clone());
            move || {
                while !done.load(Ordering::SeqCst) {
                    member.view("concept:salary", None).unwrap();
                }
            }
        });
        // Restrict, with the reader asking all the while.
        graph.sync(&Default::default()).unwrap();
        done.store(true, Ordering::SeqCst);
        asking.join().unwrap();
        assert!(member.view("concept:salary", None).unwrap().is_none(), "a reader kept what a sync restricted");
        // Open again for the next round.
        graph.sync(&Default::default()).unwrap();
    }
}
