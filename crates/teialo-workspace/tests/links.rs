//! Links between the terms of different glossaries (#68): they inform, and
//! nothing is merged; a person confirms each, and sees all it would join.

use std::path::Path;

use teialo_core::{Layer, Object};
use teialo_store::MemoryStore;
use teialo_workspace::graph::{Acceptance, ContextRequest, EntityRequest, ExportRequest, Graph, GraphBuilder, LinkKind, ProposalRequest, SssomReport};
use teialo_workspace::pack::{PackSource, PackText};
use teialo_workspace::{SyncOutcome, Workspace, links};

const FINANCE: &str = r#"
entities:
  - { id: glossary:finance, type: Glossary, label: Finance }
  - { id: "fin:revenue", type: BusinessConcept, label: Revenue, definition: "Money earned from paid orders, without tax.", relations: [{ predicate: in_glossary, target: "glossary:finance" }] }
  - { id: "fin:margin", type: BusinessConcept, label: Margin, definition: Revenue less costs., relations: [{ predicate: in_glossary, target: "glossary:finance" }] }
"#;
const SALES: &str = r#"
entities:
  - { id: glossary:sales, type: Glossary, label: Sales }
  - { id: "sal:revenues", type: BusinessConcept, label: Revenues, definition: "Everything we invoiced, with tax.", relations: [{ predicate: in_glossary, target: "glossary:sales" }] }
  - { id: "sal:turnover", type: BusinessConcept, label: Turnover, aliases: [margin], definition: Sales in a year., relations: [{ predicate: in_glossary, target: "glossary:sales" }] }
"#;
const GROUP: &str = r#"
entities:
  - { id: glossary:group, type: Glossary, label: Group }
  - { id: "grp:income", type: BusinessConcept, label: Income, definition: What the group reports., relations: [{ predicate: in_glossary, target: "glossary:group" }] }
"#;

fn text(id: &str, layer: Layer, yaml: &str) -> PackText {
    PackText::new(id, layer).file("pack.yaml", yaml)
}

fn packs() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs").canonicalize().unwrap()
}

fn builder() -> GraphBuilder {
    Graph::builder()
        .source(PackSource::new("vocabulary", Layer::Central, packs().join("catalog-glossary")))
        .source(text("finance", Layer::Central, FINANCE))
        .source(text("sales", Layer::Central, SALES))
        .source(text("group", Layer::Central, GROUP))
}

/// A graph whose links go to a pack on disk.
struct Team {
    dir: tempfile::TempDir,
    store: MemoryStore,
}

impl Team {
    fn new(sources: &[(&str, &str)], repo: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".ontology")).unwrap();
        std::fs::write(dir.path().join(".ontology/pack.yaml"), repo).unwrap();
        for (id, yaml) in sources {
            std::fs::create_dir(dir.path().join(id)).unwrap();
            std::fs::write(dir.path().join(id).join("pack.yaml"), yaml).unwrap();
        }
        let team = Self { dir, store: MemoryStore::new() };
        team.configure(&sources.iter().map(|(id, _)| *id).collect::<Vec<_>>());
        team
    }

    fn configure(&self, sources: &[&str]) {
        let mut config = format!(
            "[[source]]\nid = \"vocabulary\"\nlayer = \"central\"\nkind = \"pack\"\npath = {:?}\n\n[[source]]\nid = \"repo\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \".ontology\"\n",
            packs().join("catalog-glossary")
        );
        for id in sources {
            config += &format!("\n[[source]]\nid = \"{id}\"\nlayer = \"central\"\nkind = \"pack\"\npath = \"{id}\"\n");
        }
        std::fs::write(self.dir.path().join("teialo.toml"), config).unwrap();
    }

    fn all(repo: &str) -> Self {
        Self::new(&[("finance", FINANCE), ("sales", SALES), ("group", GROUP)], repo)
    }

    fn graph(&self) -> Graph {
        let store = self.store.clone();
        let graph = Graph::open(Workspace::load(self.dir.path()).unwrap().with_store_opener(move || Ok(Box::new(store.clone())))).unwrap();
        for report in graph.sync(&Default::default()).unwrap() {
            assert!(matches!(report.outcome, SyncOutcome::Synced { .. }), "{report:?}");
        }
        graph
    }
}

fn link(from: &str, predicate: &str, to: &str, why: &str) -> ProposalRequest {
    ProposalRequest {
        subject: from.into(),
        predicate: predicate.into(),
        object: Object::Entity(to.into()),
        qualifiers: Default::default(),
        valid: Default::default(),
        rationale: why.into(),
        evidence: Vec::new(),
    }
}

fn stated(from: &str, predicate: &str, to: &str) -> String {
    format!("entities:\n  - {{ id: '{from}', relations: [{{ predicate: {predicate}, target: '{to}' }}] }}\n")
}

fn linked(graph: &Graph, id: &str) -> Vec<String> {
    graph.entity(EntityRequest { id: id.into(), ..Default::default() }).unwrap().linked
}

#[test]
fn an_answer_about_a_term_gives_the_linked_one_with_its_source() {
    let team = Team::all("entities: []\n");
    let graph = team.graph();
    assert!(linked(&graph, "fin:revenue").is_empty());
    let proposal = graph.propose(link("fin:revenue", "close_to", "sal:revenues", "Both teams use it for sales income")).unwrap();
    assert!(linked(&graph, "fin:revenue").is_empty(), "a suggestion does nothing");
    graph.accept_proposal(&proposal.digest, "Ada").unwrap();

    let lines = linked(&graph, "fin:revenue");
    assert_eq!(
        lines,
        [
            "close to sal:revenues \"Revenues\": Everything we invoiced, with tax. (from Sales); linked by Ada: Both teams use it for sales income [repo reviewed]"
        ]
    );
    // From the other end too, and neither took the other's facts.
    let other = graph.entity(EntityRequest { id: "sal:revenues".into(), ..Default::default() }).unwrap();
    assert!(other.linked[0].starts_with("close to fin:revenue \"Revenue\": Money earned"), "{:?}", other.linked);
    assert!(other.facts.iter().all(|f| !f.contains("Money earned")), "{:?}", other.facts);

    let answer = graph.context(ContextRequest { terms: vec!["margin".into()], ids: vec!["fin:revenue".into()], ..Default::default() }).unwrap();
    assert!(answer.linked.iter().any(|l| l.starts_with("fin:revenue: close to sal:revenues")), "{:?}", answer.linked);
    assert!(answer.relationships.iter().all(|r| !r.contains("close_to")), "said once: {:?}", answer.relationships);
}

#[test]
fn a_shared_name_is_suggested_once_and_a_person_decides() {
    let team = Team::all("entities: []\n");
    let graph = team.graph();
    let found = graph.suggest_links().unwrap();
    let pending = graph.pending_proposals().unwrap();
    let mut pairs: Vec<_> = pending.iter().map(|p| (p.request.subject.as_str(), p.request.predicate.as_str(), p.request.object.entity().unwrap())).collect();
    pairs.sort();
    assert_eq!(pairs, [("fin:margin", "close_to", "sal:turnover"), ("fin:revenue", "close_to", "sal:revenues")]);
    assert_eq!((found.proposals.len(), found.more), (2, 0));
    assert!(pending.iter().any(|p| p.request.rationale.contains("In Sales") || p.request.rationale.contains("in Sales")), "{pending:?}");
    assert!(graph.links().unwrap().is_empty());

    graph.reject_proposal(&found.proposals[0]).unwrap();
    graph.accept_proposal(&found.proposals[1], "Ada").unwrap();
    assert!(graph.suggest_links().unwrap().proposals.is_empty(), "neither comes back");
    assert_eq!(graph.links().unwrap().len(), 1);
}

#[test]
fn a_rejected_link_is_known_again_whatever_the_words_and_the_end() {
    let team = Team::all("entities: []\n");
    let graph = team.graph();
    let first = graph.propose(link("grp:income", "same_as", "fin:revenue", "They look alike")).unwrap();
    graph.reject_proposal(&first.digest).unwrap();
    let again = graph.propose(link("fin:revenue", "same_as", "grp:income", "Another agent thinks so too")).unwrap();
    assert_eq!((again.digest, format!("{:?}", again.status)), (first.digest, "Rejected".to_string()));
    assert!(graph.pending_proposals().unwrap().is_empty());
    let broader = graph.propose(link("grp:income", "broader_elsewhere", "fin:margin", "x")).unwrap();
    graph.reject_proposal(&broader.digest).unwrap();
    let turned = graph.propose(link("fin:margin", "narrower_elsewhere", "grp:income", "y")).unwrap();
    assert_eq!(turned.digest, broader.digest);
    // Another kind of link is another question, and the reviewer is told.
    let close = graph.propose(link("fin:revenue", "close_to", "grp:income", "At least close")).unwrap();
    assert_eq!(format!("{:?}", close.status), "Pending");
    let warnings = graph.pending_proposals().unwrap().remove(0).link.unwrap().warnings;
    assert!(warnings[0].contains("rejected “same as”"), "{warnings:?}");
}

#[test]
fn same_as_carries_over_only_after_the_whole_chain_was_seen() {
    let team = Team::all(&stated("fin:revenue", "same_as", "sal:revenues"));
    let graph = team.graph();
    let proposal = graph.propose(link("sal:revenues", "same_as", "grp:income", "One figure")).unwrap();
    let review = graph.pending_proposals().unwrap().remove(0).link.unwrap();
    assert_eq!(review.same.ids(), ["fin:revenue", "grp:income", "sal:revenues"]);
    assert!(review.same.joined_by[0].starts_with("fin:revenue same as sal:revenues, linked"), "{:?}", review.same.joined_by);

    let refused = graph.accept_proposal(&proposal.digest, "Ada").unwrap_err().to_string();
    assert!(refused.contains("3 terms mean the same: fin:revenue, grp:income, sal:revenues"), "{refused}");
    let seen: Vec<String> = ["sal:revenues", "grp:income"].map(String::from).into();
    assert!(graph.accept_as(&proposal.digest, "Ada", &Acceptance { seen: Some(&seen), ..Default::default() }).is_err(), "what they saw is out of date");
    graph.accept_as(&proposal.digest, "Ada", &Acceptance { seen: Some(&review.same.ids()), ..Default::default() }).unwrap();

    let lines = linked(&graph, "fin:revenue");
    assert!(lines.len() == 2 && lines[1].starts_with("same as grp:income") && lines[1].contains("through sal:revenues"), "{lines:?}");
    let known = graph.propose(link("fin:revenue", "same_as", "grp:income", "z")).unwrap_err().to_string();
    assert!(known.contains("the same already"), "{known}");
}

#[test]
fn a_person_can_accept_a_link_as_another_kind() {
    let team = Team::all(&stated("fin:revenue", "same_as", "sal:revenues"));
    let graph = team.graph();
    let proposal = graph.propose(link("sal:revenues", "same_as", "grp:income", "One figure")).unwrap();
    // Only `same as` joins the others, so this needs no look at the chain.
    graph.accept_as(&proposal.digest, "Ada", &Acceptance { link: Some(LinkKind::Broader), ..Default::default() }).unwrap();
    assert!(linked(&graph, "sal:revenues").iter().any(|l| l.starts_with("broader term grp:income")));
    assert!(linked(&graph, "grp:income").iter().any(|l| l.starts_with("narrower term sal:revenues")));
    assert_eq!(linked(&graph, "fin:revenue").len(), 1);

    let note = graph.propose(link("fin:margin", "owner", "grp:income", "x")).unwrap();
    assert!(graph.accept_as(&note.digest, "Ada", &Acceptance { link: Some(LinkKind::Same), ..Default::default() }).is_err());
}

#[test]
fn a_link_to_a_source_that_is_gone_is_broken_and_kept() {
    let team = Team::all(&stated("fin:revenue", "same_as", "sal:revenues"));
    let graph = team.graph();
    let before = graph.links().unwrap();
    assert!(!before[0].broken());
    team.configure(&["finance", "group"]);
    let graph = team.graph();
    let after = graph.links().unwrap();
    assert!(after.len() == 1 && after[0].broken() && after[0].to.missing, "{after:?}");
    assert!(linked(&graph, "fin:revenue")[0].contains("⚠ BROKEN LINK: no source here describes it"));
    assert_eq!(
        links::lost(&before, &after, graph.workspace()),
        ["a link is broken: fin:revenue same as sal:revenues. No source here describes sal:revenues any more."]
    );
    assert!(links::lost(&after, &after, graph.workspace()).is_empty(), "said once");
}

#[test]
fn a_link_that_goes_with_its_source_is_told() {
    let sales = SALES.to_string() + "  - { id: \"sal:turnover\", relations: [{ predicate: same_as, target: \"grp:income\" }] }\n";
    let team = Team::new(&[("finance", FINANCE), ("sales", &sales), ("group", GROUP)], "entities: []\n");
    let before = team.graph().links().unwrap();
    assert_eq!(before.len(), 1);
    team.configure(&["finance", "group"]);
    let graph = team.graph();
    let told = links::lost(&before, &graph.links().unwrap(), graph.workspace());
    assert_eq!(told, ["a link went with its source sales: grp:income same as sal:turnover."]);
}

#[test]
fn meanings_of_one_word_are_not_suggested_and_warned_about() {
    let meanings = "entities:\n  - { id: \"fin:revenue\", relations: [{ predicate: meaning_of, target: \"concept:revenue\" }] }\n  - { id: \"sal:revenues\", relations: [{ predicate: meaning_of, target: \"concept:revenue\" }] }\n  - { id: \"concept:revenue\", type: BusinessConcept, label: Income in general }\n";
    let team = Team::all(meanings);
    let graph = team.graph();
    graph.suggest_links().unwrap();
    assert!(graph.pending_proposals().unwrap().iter().all(|p| p.request.subject != "fin:revenue"));
    let proposal = graph.propose(link("fin:revenue", "same_as", "sal:revenues", "x")).unwrap();
    assert!(proposal.warnings.iter().any(|w| w.contains("Teams count concept:revenue differently")), "{:?}", proposal.warnings);
}

#[test]
fn two_terms_of_one_glossary_that_would_be_the_same_are_pointed_out() {
    let team = Team::all(&stated("fin:revenue", "same_as", "grp:income"));
    let graph = team.graph();
    let proposal = graph.propose(link("grp:income", "same_as", "fin:margin", "x")).unwrap();
    assert!(proposal.warnings.iter().any(|w| w.contains("fin:margin and fin:revenue are separate terms of Finance")), "{:?}", proposal.warnings);
    assert!(graph.propose(link("grp:income", "same_as", "grp:income", "x")).is_err());
    let text = ProposalRequest { object: Object::Literal("Margin".into()), ..link("grp:income", "same_as", "x", "x") };
    assert!(graph.propose(text).is_err());
}

#[test]
fn a_graph_without_the_words_for_links_has_none() {
    let graph = Graph::builder().source(text("own", Layer::Repository, "types: [{ id: Term }]\nentities: [{ id: a, type: Term }]\n")).build().unwrap();
    graph.sync(&Default::default()).unwrap();
    assert!(graph.links().unwrap().is_empty());
    assert!(graph.suggest_links().is_err());
}

// ---- SSSOM ----

const MAPPINGS: &str = "#curie_map:
#  f: \"https://finance.example.com/\"
#  g: \"https://group.example.com/t#\"
#mapping_set_id: \"https://group.example.com/links\"
#license: \"https://creativecommons.org/licenses/by/4.0/\"
#mapping_date: \"2026-11-02\"
subject_id\tsubject_label\tpredicate_id\tpredicate_modifier\tobject_id\tmapping_justification\tauthor_label\treviewer_label\tconfidence\tother\tcomment
f:revenue\tRevenue\tskos:exactMatch\t\tg:income\tsemapv:ManualMappingCuration\tAda|Grace\t\t0.9\t\t\"They agreed, \"\"for now\"\"\"
f:margin\tMargin\tskos:closeMatch\t\tg:profit\tsemapv:LexicalMatching\t\t\t0.4\t\t
f:margin\tMargin\tskos:exactMatch\tNot\tg:income\tsemapv:ManualMappingCuration\tAda\t\t\t\t
f:tax\tTax\tskos:exactMatch\t\tsssom:NoTermFound\tsemapv:ManualMappingCuration\tAda\t\t\t\t
f:cost\tCost\trdfs:seeAlso\t\tg:spend\tsemapv:UnspecifiedMatching\tAda\tGrace\t\thello\t
";

fn mapped(text: &str, settings: &str) -> (tempfile::TempDir, Result<(Graph, Vec<String>), String>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("links.sssom.tsv"), text).unwrap();
    let config = format!(
        "[export]\nbase = \"https://data.example.com/o/\"\nlicense = \"https://example.com/licence\"\n\n[[source]]\nid = \"links\"\nlayer = \"central\"\nkind = \"sssom\"\npath = \"links.sssom.tsv\"\n{settings}\n[[source]]\nid = \"vocabulary\"\nlayer = \"central\"\nkind = \"pack\"\npath = {:?}\n",
        packs().join("catalog-glossary")
    );
    std::fs::write(dir.path().join("teialo.toml"), config).unwrap();
    let store = MemoryStore::new();
    let graph = Graph::open(Workspace::load(dir.path()).unwrap().with_store_opener(move || Ok(Box::new(store.clone())))).unwrap();
    let mut found = Ok(Vec::new());
    for report in graph.sync(&Default::default()).unwrap() {
        match report.outcome {
            SyncOutcome::Synced { notes, .. } if report.source_id == "links" => found = Ok(notes),
            SyncOutcome::Failed { error, .. } => found = Err(error),
            _ => {}
        }
    }
    (dir, found.map(|notes| (graph, notes)))
}

fn sssom(graph: &Graph) -> (String, SssomReport) {
    let mut out = Vec::new();
    let report = graph.export_sssom(&ExportRequest::default(), &mut out).unwrap();
    (String::from_utf8(out).unwrap(), report)
}

#[test]
fn links_come_in_from_sssom_with_who_and_why() {
    let (_dir, read) = mapped(MAPPINGS, "");
    let (graph, notes) = read.unwrap();
    let links = graph.links().unwrap();
    assert_eq!(links.len(), 2, "{links:?}");
    let same = links.iter().find(|l| l.kind == LinkKind::Same).unwrap();
    let by = &same.stated[0];
    assert!(same.confirmed && (by.by.as_deref(), by.why.as_deref(), by.confidence) == (Some("Ada, Grace"), Some("They agreed, \"for now\""), Some(0.9)));
    let guess = links.iter().find(|l| l.kind == LinkKind::Close).unwrap();
    assert!(!guess.confirmed, "a tool's guess is not a person's word");
    // Which a person can look at like any other suggestion. These terms are described nowhere here, so not yet.
    assert!(graph.suggest_links().is_err() || graph.pending_proposals().unwrap().is_empty());
    let said = notes.join("\n");
    for part in [
        "1 link was made by a tool",
        "left out rows that say two terms do not match: 1",
        "left out rows that say no matching term was found: 1",
        "rdfs:seeAlso 1",
        "other 1",
        "its licence is https://creativecommons.org",
    ] {
        assert!(said.contains(part), "{part}\n{said}");
    }
    assert!(!said.contains("whole addresses"), "{said}");
}

#[test]
fn links_go_out_as_sssom_and_come_back_the_same() {
    let (_dir, read) = mapped(MAPPINGS, "");
    let (graph, _) = read.unwrap();
    let (text, report) = sssom(&graph);
    assert_eq!((report.links, report.unlicensed, report.broken), (3, false, 3), "{text}");
    let header = "#curie_map:\n#  ns1: \"https://finance.example.com/\"\n#  ns2: \"https://group.example.com/t#\"\n#mapping_set_id: \"https://data.example.com/o/mapping-set/links\"\n#license: \"https://example.com/licence\"\nsubject_id\tpredicate_id\tobject_id\tmapping_justification\tauthor_label\tmapping_date\tconfidence\tcomment\n";
    assert!(text.starts_with(header), "{text}");
    assert!(
        text.contains(
            "ns1:revenue\tskos:exactMatch\tns2:income\tsemapv:ManualMappingCuration\tAda, Grace\t2026-11-02\t0.9\t\"They agreed, \"\"for now\"\"\"\n"
        ),
        "{text}"
    );
    assert!(text.contains("rdfs:seeAlso"), "{text}");
    assert_eq!(text, sssom(&graph).0);
    let (_dir, again) = mapped(&text, "");
    let (again, _) = again.unwrap();
    assert_eq!(again.links().unwrap(), graph.links().unwrap());
    assert_eq!(sssom(&again).0, text);
}

#[test]
fn a_link_that_a_tool_made_waits_for_a_person() {
    let team = Team::all("entities: []\n");
    std::fs::write(
        team.dir.path().join("links.tsv"),
        "#curie_map:\n#  o: \"urn:x-teialo:\"\nsubject_id\tpredicate_id\tobject_id\tmapping_justification\tconfidence\no:fin:margin\tskos:exactMatch\to:grp:income\tsemapv:LexicalMatching\t0.6\n",
    )
    .unwrap();
    let config = team.dir.path().join("teialo.toml");
    let more = "\n[[source]]\nid = \"tool\"\nlayer = \"central\"\nkind = \"sssom\"\npath = \"links.tsv\"\n";
    std::fs::write(&config, std::fs::read_to_string(&config).unwrap() + more).unwrap();
    let graph = team.graph();
    assert!(linked(&graph, "fin:margin")[0].ends_with("; no person has confirmed it"));
    graph.suggest_links().unwrap();
    let pending = graph.pending_proposals().unwrap();
    let found = pending.iter().find(|p| p.request.object.entity() == Some("grp:income") || p.request.subject == "grp:income").expect("suggested");
    assert!(found.request.predicate == "same_as" && found.request.rationale.contains("confidence 0.6"), "{found:?}");
    graph.accept_proposal(&found.digest, "Ada").unwrap();
    assert!(graph.links().unwrap().iter().all(|l| l.confirmed));
}

#[test]
fn a_file_that_is_not_as_the_standard_says_keeps_the_last_good_links() {
    let undeclared = MAPPINGS.replace("#  g: \"https://group.example.com/t#\"\n", "");
    assert!(mapped(&undeclared, "").1.map(|_| ()).unwrap_err().contains("the prefix of `g:income` is not in the file's `curie_map`"));
    let redefined = MAPPINGS.replace("#  f:", "#  skos: \"https://other.example/\"\n#  f:");
    assert!(mapped(&redefined, "").1.map(|_| ()).unwrap_err().contains("another address than the standard"));
    assert!(mapped("a\tb\n1\t2\n", "").1.map(|_| ()).unwrap_err().contains("no `subject_id` column"));
    assert!(mapped(&MAPPINGS.replace("0.9", "9"), "").1.map(|_| ()).unwrap_err().contains("not a number from 0 to 1"));
}

#[test]
fn a_teams_own_links_name_the_reviewer() {
    let team = Team::all("entities: []\n");
    let graph = team.graph();
    let proposal = graph.propose(link("fin:revenue", "same_as", "sal:revenues", "One\tfigure")).unwrap();
    let (_, report) = sssom(&graph);
    assert_eq!((report.links, report.proposals, report.unlicensed), (0, 0, true));
    graph.accept_proposal(&proposal.digest, "Ada").unwrap();
    let (text, report) = sssom(&graph);
    assert_eq!((report.links, report.broken), (1, 0));
    assert!(text.contains("reviewer_label") && text.contains("\tAda\t") && text.contains("\"One\tfigure\""), "{text}");
    assert!(text.contains("fin%3Arevenue") || text.contains("fin:revenue"), "{text}");
}

#[test]
fn a_host_can_link_without_a_workspace_on_disk() {
    let graph = builder().source(text("own", Layer::Repository, &stated("fin:revenue", "close_to", "sal:revenues"))).build().unwrap();
    graph.sync(&Default::default()).unwrap();
    assert_eq!(graph.linked("sal:revenues").unwrap()[0].term.id, "fin:revenue");
}
