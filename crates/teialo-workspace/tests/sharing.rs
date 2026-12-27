//! Facts published by one team and borrowed by another (#55).

use std::path::{Path, PathBuf};

use teialo_core::{Authority, vocab};
use teialo_store::MemoryStore;
use teialo_workspace::behaviours::Behaviours;
use teialo_workspace::graph::{ContextRequest, EntityRequest, Graph};
use teialo_workspace::{SyncOutcome, Workspace, sharing};

const ANALYTICS: &str = r#"
types:
  - { id: BusinessConcept, label: Business term }
  - { id: House, label: House rule }
predicates:
  - { id: grain, label: one row is, cardinality: one }
  - { id: note, cardinality: one }
behaviours:
  - { section: House rules, types: [House], always_on: {} }
entities:
  - { id: concept:customer, type: BusinessConcept, label: Customer, definition: Anyone with a paid order., properties: { grain: one row per account } }
  - { id: concept:churn, type: BusinessConcept, label: Churn, definition: A customer who left. }
  - { id: house:one, type: House, label: Ask analytics first }
"#;

const FINANCE: &str = r#"
types:
  - { id: BusinessConcept, label: Business term }
  - { id: House, label: House rule }
behaviours:
  - { section: House rules, types: [House], always_on: {} }
entities:
  - id: concept:customer
    type: BusinessConcept
    label: Customer
claims:
  - { subject: concept:customer, predicate: note, object: { entity: "team:first" } }
  - { subject: concept:customer, predicate: note, object: { entity: "team:second" } }
"#;

struct Teams {
    dir: tempfile::TempDir,
}

impl Teams {
    fn new() -> Self {
        let teams = Self { dir: tempfile::tempdir().unwrap() };
        std::fs::create_dir(teams.dir.path().join("shared")).unwrap();
        teams.team("Analytics", ANALYTICS);
        teams.team("Finance", FINANCE);
        teams
    }

    fn team(&self, name: &str, pack: &str) {
        let root = self.root(name);
        std::fs::create_dir_all(root.join(".ontology")).unwrap();
        std::fs::write(
            root.join("teialo.toml"),
            format!("[team]\nname = \"{name}\"\nshared = \"../shared\"\n\n[[source]]\nid = \"repo\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \".ontology\"\n"),
        )
        .unwrap();
        self.pack(name, pack);
    }

    fn root(&self, name: &str) -> PathBuf {
        self.dir.path().join(name.to_lowercase())
    }

    fn pack(&self, name: &str, pack: &str) {
        std::fs::write(self.root(name).join(".ontology/pack.yaml"), pack).unwrap();
    }

    fn config(&self, name: &str, more: &str) {
        let path = self.root(name).join("teialo.toml");
        std::fs::write(&path, std::fs::read_to_string(&path).unwrap() + more).unwrap();
    }

    fn file(&self) -> PathBuf {
        self.dir.path().join("shared/analytics/repo.jsonl")
    }

    /// The team's graph in `store`, synced.
    fn synced(&self, name: &str, store: &MemoryStore) -> (Graph, Vec<(String, SyncOutcome)>) {
        let graph = Graph::new(Workspace::load(self.root(name)).unwrap(), store.clone());
        let reports = graph.sync(&Default::default()).unwrap();
        for r in reports.iter().filter(|r| r.source_id == "repo") {
            assert!(matches!(r.outcome, SyncOutcome::Synced { .. }), "{r:?}");
        }
        (graph, reports.into_iter().map(|r| (r.source_id, r.outcome)).collect())
    }

    /// What Analytics has now, published.
    fn publish(&self) -> sharing::Publication {
        let (graph, _) = self.synced("Analytics", &MemoryStore::new());
        let plan = graph.plan_publication("repo", None, false).unwrap();
        graph.publish(&plan).unwrap();
        plan
    }

    /// Finance after borrowing what is published, and its store.
    fn borrowed(&self) -> (Graph, MemoryStore) {
        let store = MemoryStore::new();
        let (graph, _) = self.synced("Finance", &store);
        graph.borrow_facts(&graph.look_at_loan("analytics/repo").unwrap()).unwrap();
        (self.synced("Finance", &store).0, store)
    }
}

/// Every fact a source stated, in words.
fn facts(graph: &Graph, source: &str) -> Vec<String> {
    graph
        .read(|_, store| {
            let mut out = Vec::new();
            for id in store.subjects()? {
                for r in store.records_about(&id)?.into_iter().filter(|r| r.provenance.source_id == source) {
                    out.push(format!("{} {} {:?} {:?} {:?}", r.claim.subject, r.claim.predicate, r.claim.object, r.claim.qualifiers, r.provenance.authority));
                }
            }
            out.sort();
            Ok(out)
        })
        .unwrap()
}

fn failure(reports: &[(String, SyncOutcome)]) -> String {
    match &reports.iter().find(|(id, _)| id == "analytics/repo").unwrap().1 {
        SyncOutcome::Failed { error, .. } => error.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn both_teams_hold_the_same_facts() {
    let teams = Teams::new();
    let plan = teams.publish();
    assert_eq!((plan.version, plan.withheld, plan.path.as_path()), (1, 0, teams.root("Analytics").join("../shared/analytics/repo.jsonl").as_path()));
    let kinds: Vec<_> = plan.kinds.iter().map(|k| (k.name.as_str(), k.things.join(", "))).collect();
    assert!(kinds.contains(&("Business term", "Churn, Customer".into())), "{kinds:?}");

    // Everything but how types and predicates are set up arrives by default.
    let (graph, store) = teams.borrowed();
    let (analytics, _) = teams.synced("Analytics", &MemoryStore::new());
    let things = |facts: Vec<String>| facts.into_iter().filter(|f| f.starts_with("concept:") || f.starts_with("house:")).collect::<Vec<_>>();
    assert_eq!(things(facts(&graph, "analytics/repo")), things(facts(&analytics, "repo")));
    assert_eq!(facts(&graph, "analytics/repo"), things(facts(&graph, "analytics/repo")));

    // With all of it adopted, every fact is the same.
    teams.config("Finance", "adopt = [\"BusinessConcept\", \"House\", \"grain\", \"note\"]\n");
    let (graph, _) = teams.synced("Finance", &store);
    assert_eq!(facts(&graph, "analytics/repo"), facts(&analytics, "repo"));
}

#[test]
fn a_fact_says_which_team_it_is_from() {
    let teams = Teams::new();
    teams.publish();
    let (graph, _) = teams.borrowed();
    let entity = graph.entity(EntityRequest { id: "concept:churn".into(), ..Default::default() }).unwrap();
    assert!(entity.facts.iter().any(|f| f.contains("A customer who left.") && f.ends_with("[analytics/repo reviewed by Analytics]")), "{:?}", entity.facts);
    let around = graph.context(ContextRequest { ids: vec!["concept:churn".into()], ..Default::default() }).unwrap();
    assert!(serde_json::to_string(&around).unwrap().contains("analytics/repo"));

    let pages = graph.wiki_pages().unwrap();
    let churn = pages.values().find(|p| p.contains("# Churn")).unwrap();
    assert!(!churn.contains("## Agreed"), "another team's review is not ours: {churn}");
    // Ours and theirs, of one thing.
    let customer = pages.values().find(|p| p.contains("# Customer")).unwrap();
    assert!(customer.contains("## From other teams") && customer.contains("one row per account"), "{customer}");

    let digest = graph.digest(&Default::default()).unwrap();
    assert!(
        digest.contains("concept:customer") && !digest.contains("Churn") && !digest.contains("paid order") && !digest.contains("one row per account"),
        "{digest}"
    );
    let status = graph.status().unwrap();
    let state = status.sources.iter().find(|s| s.source_id == "analytics/repo").unwrap();
    assert!(state.version.as_deref().unwrap().starts_with("v1 of 20"), "{state:?}");
}

#[test]
fn a_borrowed_set_cannot_change_how_our_facts_are_read() {
    let teams = Teams::new();
    let (before, _) = teams.synced("Finance", &MemoryStore::new());
    let ours = before.view("concept:customer", None).unwrap().unwrap();
    assert_eq!(ours.property("note").unwrap().values.len(), 2, "many values, as we did not say otherwise");
    let rules = |graph: &Graph| graph.entity(EntityRequest { id: "concept:customer".into(), ..Default::default() }).unwrap().team_standards;
    let schema = |graph: &Graph| graph.read(|ws, store| Ok(format!("{:?} {:?}", ws.schema(store)?, Behaviours::load(ws, store)?))).unwrap();

    teams.publish();
    let (graph, store) = teams.borrowed();
    let view = graph.view("concept:customer", None).unwrap().unwrap();
    assert!(view.property("note").unwrap().conflict.is_none(), "their cardinality is not ours");
    assert_eq!(rules(&graph), [""; 0], "their rule is not in every answer, although we have the type");
    assert_eq!(schema(&graph), schema(&before));

    assert!(graph.overview(Default::default()).unwrap().standards.is_empty());

    // Adopted, by name, and only what was named.
    teams.config("Finance", "adopt = [\"note\", \"nothing\"]\n");
    let (graph, reports) = teams.synced("Finance", &store);
    assert!(graph.view("concept:customer", None).unwrap().unwrap().property("note").unwrap().conflict.is_some());
    assert_eq!(rules(&graph), [""; 0]);
    let SyncOutcome::Synced { notes, .. } = &reports.iter().find(|(id, _)| id == "analytics/repo").unwrap().1 else { panic!("{reports:?}") };
    assert!(notes[0].contains("`BusinessConcept`, `House`, `grain`") && !notes[0].contains("`note`") && notes[1].contains("`nothing`"), "{notes:?}");
}

#[test]
fn a_bad_file_leaves_the_last_good_facts() {
    let teams = Teams::new();
    teams.publish();
    let first = std::fs::read(teams.file()).unwrap();
    let (graph, store) = teams.borrowed();
    let good = facts(&graph, "analytics/repo");
    let still = |why: &str| {
        let (graph, reports) = teams.synced("Finance", &store);
        assert!(failure(&reports).contains(why), "{why}: {}", failure(&reports));
        facts(&graph, "analytics/repo")
    };

    // Damaged, cut short as by a copy that was interrupted, and gone.
    std::fs::write(teams.file(), String::from_utf8(first.clone()).unwrap().replace("who left", "who stayed")).unwrap();
    assert_eq!(still("damaged"), good);
    std::fs::write(teams.file(), &first[..first.len() / 2]).unwrap();
    assert_eq!(still("damaged"), good);
    std::fs::remove_file(teams.file()).unwrap();
    assert_eq!(still("there is no file"), good);

    // A newer one replaces the whole set, and the older one cannot come back.
    std::fs::write(teams.file(), &first).unwrap();
    teams.pack(
        "Analytics",
        &ANALYTICS.replace("A customer who left.", "No order for a year.").replace("  - { id: house:one, type: House, label: Ask analytics first }\n", ""),
    );
    assert_eq!(teams.publish().version, 2);
    let (graph, _) = teams.synced("Finance", &store);
    let newer = facts(&graph, "analytics/repo");
    assert!(newer.iter().any(|f| f.contains("No order for a year.")) && !newer.iter().any(|f| f.contains("who left") || f.contains("house:one")), "{newer:?}");
    std::fs::write(teams.file(), &first).unwrap();
    assert_eq!(still("older than version 2"), newer);
}

#[test]
fn nothing_limited_is_in_the_file_and_nothing_says_so() {
    let teams = Teams::new();
    let open = teams.publish();
    let published = std::fs::read_to_string(teams.file()).unwrap();
    // One limited fact, one limited thing, and a link to it.
    teams.pack(
        "Analytics",
        &(ANALYTICS.to_string()
            + r#"  - { id: concept:layoffs, type: BusinessConcept, label: Layoffs, properties: { onto:scope: board, about: concept:customer } }
claims:
  - { subject: concept:churn, predicate: salary, object: { literal: "90k" }, qualifiers: { onto:scope: board } }
  - { subject: concept:churn, predicate: relates_to, object: { entity: concept:layoffs } }
"#),
    );
    let again = teams.publish();
    assert!(again.withheld >= 5, "the publisher is told: {}", again.withheld);
    // Not even a new version says that something was added.
    assert!(again.unchanged && again.version == open.version);
    assert_eq!(std::fs::read_to_string(teams.file()).unwrap(), published);
    for secret in ["ayoffs", "90k", "board", "salary", "scope", "withheld"] {
        assert!(!published.contains(secret), "{secret}");
    }
    // Alone in a new place, it is the same.
    std::fs::remove_file(teams.file()).unwrap();
    teams.publish();
    let fresh = std::fs::read_to_string(teams.file()).unwrap();
    assert!(!["ayoffs", "90k", "board", "salary"].iter().any(|s| fresh.contains(s)));
    assert_eq!(fresh.lines().count(), published.lines().count());
}

#[test]
fn nothing_is_shared_by_accident() {
    let teams = Teams::new();
    let (graph, _) = teams.synced("Analytics", &MemoryStore::new());
    graph.plan_publication("repo", None, false).unwrap();
    assert!(!teams.dir.path().join("shared/analytics").exists(), "a plan writes nothing");

    // Another person's access, another team's facts, and no name.
    teams.config("Finance", "\n[[source]]\nid = \"catalog\"\nlayer = \"central\"\nkind = \"command\"\ncommand = [\"true\"]\n");
    teams.publish();
    let store = MemoryStore::new();
    let (graph, _) = teams.synced("Finance", &store);
    graph.borrow_facts(&graph.look_at_loan("analytics/repo").unwrap()).unwrap();
    let (graph, _) = teams.synced("Finance", &store);
    let why = |source: &str| graph.plan_publication(source, None, false).unwrap_err().to_string();
    assert!(why("analytics/repo").contains("another team's"), "{}", why("analytics/repo"));
    assert!(why("nope").contains("unknown source"));
    let refused = |source: &str| sharing::own_access(graph.workspace(), source);
    assert!(refused("catalog").unwrap().contains("own access") && refused("repo").is_none());
    std::fs::write(teams.root("Analytics").join("teialo.toml"), "[[source]]\nid = \"repo\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \".ontology\"\n")
        .unwrap();
    let (graph, _) = teams.synced("Analytics", &MemoryStore::new());
    assert!(graph.plan_publication("repo", Some(Path::new("/nowhere")), false).unwrap_err().to_string().contains("whose facts these are"));
}

#[test]
fn a_loan_is_looked_at_first() {
    let teams = Teams::new();
    teams.publish();
    teams.pack("Finance", &FINANCE.replace("    label: Customer\n", "    label: Client\n"));
    let (graph, _) = teams.synced("Finance", &MemoryStore::new());
    let [offer] = &graph.offers().unwrap()[..] else { panic!() };
    assert_eq!((offer.id.as_str(), offer.borrowed, offer.held), ("analytics/repo", false, None));
    let loan = graph.look_at_loan("analytics/repo").unwrap();
    assert_eq!((loan.shared, loan.disagreements), (vec!["concept:customer".to_string()], vec!["concept:customer".to_string()]));
    assert_eq!(loan.settings, ["BusinessConcept", "House", "grain", "note"]);
    let own = teams.synced("Analytics", &MemoryStore::new()).0;
    assert!(own.offers().unwrap().is_empty(), "our own file is not on offer to us");
    assert!(own.look_at_loan("analytics/repo").unwrap_err().to_string().contains("your own team"));

    let reader = graph.for_reader(|_: &[String]| false);
    assert!(reader.borrow_facts(&graph.look_at_loan("analytics/repo").unwrap()).is_err());
    let again = reader.with_workspace(Workspace::load(teams.root("Finance")).unwrap());
    assert!(again.sync(&Default::default()).is_err(), "still that reader's graph, which only reads");

    let (graph, _) = teams.borrowed();
    assert_eq!(graph.offers().unwrap()[0].held, Some(1));
    assert!(graph.look_at_loan("analytics/repo").unwrap_err().to_string().contains("already borrowed"));
}

/// The other team may publish while a person reads what they would get.
#[test]
fn what_was_looked_at_is_what_is_borrowed() {
    let teams = Teams::new();
    teams.publish();
    let store = MemoryStore::new();
    let (graph, _) = teams.synced("Finance", &store);
    let loan = graph.look_at_loan("analytics/repo").unwrap();
    teams.pack("Analytics", &ANALYTICS.replace("label: Customer,", "label: Account,"));
    teams.publish();

    graph.borrow_facts(&loan).unwrap();
    let graph = graph.with_workspace(Workspace::load(teams.root("Finance")).unwrap());
    let held = facts(&graph, "analytics/repo");
    assert_eq!(held.len(), loan.facts);
    assert!(held.iter().any(|f| f.contains("Customer")) && !held.iter().any(|f| f.contains("Account")), "{held:#?}");

    graph.sync(&Default::default()).unwrap();
    assert!(facts(&graph, "analytics/repo").iter().any(|f| f.contains("Account")), "the next sync gets the newer version");
}

#[test]
fn only_a_borrowed_source_can_look_like_one() {
    let teams = Teams::new();
    let load = |id: &str, kind: &str| {
        std::fs::write(teams.root("Finance").join("teialo.toml"), format!("[[source]]\nid = \"{id}\"\nlayer = \"central\"\nkind = \"{kind}\"\npath = \"x\"\n"))
            .unwrap();
        Workspace::load(teams.root("Finance")).map(drop).map_err(|e| e.to_string())
    };
    load("analytics/repo", "borrowed").unwrap();
    assert!(load("repo", "borrowed").unwrap_err().contains("must name the team"));
    assert!(load("analytics/repo", "pack").unwrap_err().contains("only a borrowed source"));
    for id in ["a/b/c", "/b", "a/", "/"] {
        assert!(load(id, "borrowed").is_err(), "{id}");
    }
    // The file must be the one the id names.
    teams.publish();
    std::fs::write(
        teams.root("Finance").join("teialo.toml"),
        "[[source]]\nid = \"sales/repo\"\nlayer = \"central\"\nkind = \"borrowed\"\npath = \"../shared/analytics/repo.jsonl\"\n",
    )
    .unwrap();
    let (graph, reports) = teams.synced("Finance", &MemoryStore::new());
    let SyncOutcome::Failed { error, .. } = &reports[0].1 else { panic!("{reports:?}") };
    assert!(error.contains("holds `analytics/repo`"), "{error}");
    assert!(facts(&graph, "sales/repo").is_empty());
}

#[test]
fn another_team_cannot_say_what_a_word_means_here() {
    let teams = Teams::new();
    let words = "\nbehaviours:\n  - { section: Words, types: [BusinessConcept], meanings: { of: meaning_of, default: usual } }";
    let said = r#"claims:
  - { subject: concept:payer, predicate: meaning_of, object: { entity: concept:customer } }
  - { subject: concept:customer, predicate: usual, object: { entity: concept:payer } }
"#;
    teams.pack("Analytics", &format!("{ANALYTICS}{said}"));
    teams.pack("Finance", &FINANCE.replacen("\nbehaviours:", words, 1));
    teams.publish();
    let (graph, _) = teams.borrowed();
    let [word] = &graph.meanings().unwrap()[..] else { panic!() };
    assert_eq!((word.meanings.len(), &word.chosen), (1, &None), "their meaning is known here, but not chosen: {word:?}");
}

#[test]
fn a_borrowed_default_or_scope_does_not_count() {
    let teams = Teams::new();
    teams.pack(
        "Analytics",
        &ANALYTICS.replace("{ id: concept:churn, type: BusinessConcept", "{ id: concept:churn, type: BusinessConcept, properties: { note: hello }"),
    );
    teams.publish();
    // Written by hand: a file that says our own customer is limited to them.
    let text = std::fs::read_to_string(teams.file()).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    lines.pop();
    let scope = r#"{"claim":{"subject":"concept:customer","predicate":"onto:scope","object":{"literal":"them"}},"authority":"reviewed"}"#;
    lines.push(scope);
    let body = lines.join("\n") + "\n";
    std::fs::write(teams.file(), format!("{body}{{\"sha256\":\"{}\"}}\n", teialo_core::digest::hex_sha256(body.as_bytes()))).unwrap();
    let (graph, store) = teams.borrowed();
    let scoped = |graph: &Graph| graph.read(|_, store| Ok(store.records_with_predicate(vocab::SCOPE)?.len())).unwrap();
    assert_eq!(scoped(&graph), 0);
    teams.config("Finance", "adopt = [\"concept:customer\"]\n");
    assert_eq!(scoped(&teams.synced("Finance", &store).0), 0, "not even when adopted");
    let reviewed = graph
        .read(|_, store| {
            Ok(store
                .records_about("concept:churn")?
                .iter()
                .all(|r| r.provenance.authority == Authority::Reviewed && r.provenance.attributed_to.as_deref() == Some("Analytics")))
        })
        .unwrap();
    assert!(reviewed);
}
