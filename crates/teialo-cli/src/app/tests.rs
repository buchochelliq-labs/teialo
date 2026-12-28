use std::io::{Read, Write};
use std::net::TcpStream;

use teialo_store::MemoryStore;
use teialo_workspace::Workspace;
use teialo_workspace::graph::ProposalRequest;

use super::*;

const PACK: &str = r#"
types: [{ id: BusinessConcept, label: Business term }]
predicates: [{ id: grain, label: one row is }]
entities:
  - { id: concept:customer, type: BusinessConcept, label: Customer, definition: Who buys from us., properties: { grain: one row per account } }
"#;

struct Server {
    port: u16,
    /// The same graph, as an agent's process would hold it.
    graph: Graph,
    dir: tempfile::TempDir,
    _runtime: tokio::runtime::Runtime,
}

impl Server {
    fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("teialo.toml"), "[[source]]\nid = \"repo\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \".ontology\"\n").unwrap();
        std::fs::create_dir(dir.path().join(".ontology")).unwrap();
        std::fs::write(dir.path().join(".ontology/pack.yaml"), PACK).unwrap();
        let store = MemoryStore::new();
        let open = || Graph::new(Workspace::load(dir.path()).unwrap(), store.clone());
        let (graph, agents) = (open(), open());
        graph.sync(&Default::default()).unwrap();
        graph
            .propose(ProposalRequest {
                subject: "concept:customer".into(),
                predicate: "note".into(),
                object: Object::Literal("From an agent".into()),
                qualifiers: Default::default(),
                valid: Default::default(),
                rationale: "It was said".into(),
                evidence: Vec::new(),
            })
            .unwrap();
        Self { graph: agents, ..Self::over(graph, dir) }
    }

    fn over(graph: Graph, dir: tempfile::TempDir) -> Self {
        let agents = graph.with_workspace(Workspace::load(dir.path()).unwrap());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        runtime.spawn(async move { axum::serve(listener, router(graph, "Ada".into(), "k3y".into(), port)).await });
        Self { port, graph: agents, dir, _runtime: runtime }
    }

    fn send(&self, method: &str, path: &str, host: &str, key: &str, body: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nX-Teialo-Key: {key}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        (answer[9..12].parse().unwrap(), answer)
    }

    fn api(&self, path: &str, body: Option<Json_>) -> (u16, Json_) {
        let (method, body) = body.map_or(("GET", String::new()), |b| ("POST", b.to_string()));
        let (status, answer) = self.send(method, &format!("/api/{path}"), &format!("127.0.0.1:{}", self.port), "k3y", &body);
        let body = answer.split_once("\r\n\r\n").unwrap().1;
        (status, serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {answer}")))
    }
}

#[test]
fn only_the_printed_address_is_answered() {
    let server = Server::start();
    let host = format!("127.0.0.1:{}", server.port);
    assert_eq!(server.send("GET", "/api/home", &host, "wrong", "").0, 401);
    assert_eq!(server.send("POST", "/api/sync", &host, "", "").0, 401);
    // Another site's name, pointed at this machine.
    assert_eq!(server.send("GET", "/", "evil.example", "k3y", "").0, 403);
    assert_eq!(server.send("GET", "/api/home", &format!("evil.example:{}", server.port), "k3y", "").0, 403);
    let (status, page) = server.send("GET", "/", &host, "", "");
    assert_eq!(status, 200);
    assert!(page.contains("script-src 'self'") && page.contains("frame-ancestors 'none'"));
    assert!(!page.contains("k3y"), "the page does not give the key away");
}

#[test]
fn a_new_kind_of_thing_has_a_page_at_once() {
    let server = Server::start();
    let rows = json!([{ "thing": "Refunds", "kind": "Policy", "says": "Applies to", "value": "Customer" }]);
    let (_, plan) = server.api("plan", Some(rows.clone()));
    assert_eq!(plan["facts"][0]["object"]["entity"], "concept:customer");
    assert_eq!(server.api("add", Some(rows)), (200, json!({ "added": 1, "first": "policy:refunds" })));

    let (_, home) = server.api("home", None);
    let kinds: Vec<_> = home["types"].as_array().unwrap().iter().map(|t| t["label"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["Business term", "Policy"]);
    assert_eq!((home["by"].as_str(), home["pending"].as_u64()), (Some("Ada"), Some(1)));

    let (_, thing) = server.api("thing?id=policy%3Arefunds", None);
    let fact = thing["properties"].as_array().unwrap().iter().find(|p| p["predicate"] == "applies_to").unwrap();
    assert_eq!((fact["label"].as_str(), fact["facts"][0]["text"].as_str()), (Some("Applies to"), Some("Customer")));
    assert_eq!((fact["facts"][0]["sources"][0]["by"].as_str(), fact["facts"][0]["removable"].as_bool()), (Some("Ada"), Some(true)));
    let (_, customer) = server.api("thing?id=concept%3Acustomer", None);
    assert_eq!(customer["links"][0]["label"], "Refunds");
    let grain = customer["properties"].as_array().unwrap().iter().find(|p| p["predicate"] == "grain").unwrap();
    assert_eq!(grain["facts"][0]["removable"], false, "a fact written elsewhere is changed there");

    let gone = json!({ "subject": "policy:refunds", "predicate": "applies_to", "object": { "entity": "concept:customer" } });
    assert_eq!(server.api("remove", Some(gone)).0, 200);
    assert_eq!(server.api("thing?id=policy%3Arefunds", None).1["found"], false);
}

#[test]
fn a_mistake_is_explained_and_changes_nothing() {
    let server = Server::start();
    let (status, answer) = server.api("add", Some(json!([{ "thing": "", "says": "x", "value": "y" }])));
    assert_eq!((status, answer["error"].as_str()), (400, Some("row 1 needs a thing, what it says, and a value. Nothing was added")));
    assert!(!server.dir.path().join(".ontology/added.yaml").exists());
}

#[test]
fn a_layout_and_a_decision_are_kept() {
    let server = Server::start();
    let layout = json!({ "type": "BusinessConcept", "sections": [{ "title": "Rows", "show": ["grain"], "as": "cards" }] });
    assert_eq!(server.api("layout", Some(json!({ "type": "BusinessConcept", "layout": layout }))).0, 200);
    assert_eq!(server.api("home", None).1["layouts"]["BusinessConcept"]["sections"][0]["title"], "Rows");
    assert_eq!(server.api("layout", Some(json!({ "type": "BusinessConcept", "layout": null }))).0, 200);
    assert_eq!(server.api("home", None).1["layouts"], json!({}));

    let (_, waiting) = server.api("proposals", None);
    assert_eq!((waiting[0]["label"].as_str(), waiting[0]["why"].as_str()), (Some("Customer"), Some("It was said")));
    assert_eq!(server.api("decide", Some(json!({ "digest": waiting[0]["digest"], "accept": true }))).0, 200);
    assert_eq!(server.api("proposals", None).1, json!([]));
    assert!(std::fs::read_to_string(server.dir.path().join(".ontology/accepted.yaml")).unwrap().contains("Ada"));
}

#[test]
fn a_suggestion_read_in_code_shows_its_lines_and_can_be_corrected() {
    let server = Server::start();
    let code = server.dir.path().join("orders.sql");
    std::fs::write(&code, "select *\nfrom orders\nwhere paid\n").unwrap();
    let request = json!({
        "subject": "concept:customer", "predicate": "rule", "object": { "literal": "Paid only" }, "rationale": "The filter keeps them",
        "evidence": [{ "file": "orders.sql", "lines": "3", "basis": "stated" }],
    });
    let digest = server.graph.propose(serde_json::from_value(request).unwrap()).unwrap().digest;
    let (_, waiting) = server.api("proposals", None);
    let shown = waiting.as_array().unwrap().iter().find(|p| p["digest"] == json!(digest)).unwrap();
    assert_eq!((&shown["code"][0]["text"], &shown["code"][0]["basis"], &shown["entity"]), (&json!(["where paid"]), &json!("stated"), &Json_::Null));
    assert_eq!(server.api("decide", Some(json!({ "digest": digest, "accept": true, "value": "Only paid orders count" }))).0, 200);
    let pack = || std::fs::read_to_string(server.dir.path().join(".ontology/accepted.yaml")).unwrap();
    assert!(pack().contains("Only paid orders count") && pack().contains("orders.sql"));

    assert_eq!(server.api("cited", None).1, json!([]));
    std::fs::write(&code, "-- new\nselect *\nfrom orders\nwhere paid or due\n").unwrap();
    let (_, again) = server.api("cited", None);
    assert_eq!((&again[0]["text"], &again[0]["code"][0]["state"]), (&json!("Only paid orders count"), &json!("changed")));
    assert_eq!(server.api("confirm", Some(json!({ "id": again[0]["id"], "lines": "4" }))).0, 200);
    assert_eq!(server.api("cited", None).1, json!([]));
    assert!(pack().contains("lines: '4'"));
}

#[test]
fn a_team_chooses_what_a_word_means() {
    let server = Server::start();
    let pack = r#"
types: [{ id: Word }]
behaviours: [{ section: Words, types: [Word], meanings: { of: meaning_of, counted_by: counts } }]
entities:
  - { id: word:client, type: Word, label: Client }
  - { id: word:buyer, type: Word, label: Buyer, definition: Has bought., relations: [{ predicate: meaning_of, target: word:client }] }
  - { id: word:payer, type: Word, label: Payer, relations: [{ predicate: meaning_of, target: word:client }] }
  - { id: report:one, relations: [{ predicate: counts, target: word:buyer }, { predicate: counts, target: word:payer }] }
"#;
    std::fs::write(server.dir.path().join(".ontology/words.yaml"), pack).unwrap();
    assert_eq!(server.api("sync", Some(json!({}))).0, 200);
    let word = || server.api("thing?id=word%3Aclient", None).1["word"].clone();
    assert_eq!((word()["by"].as_str(), word()["options"].as_array().unwrap().len()), (Some("nobody"), 2));
    assert_eq!(server.api("meaning", Some(json!({ "word": "word:client", "meaning": "word:payer" }))).0, 200);
    assert_eq!((word()["by"].as_str(), word()["chosen"].as_str(), word()["options"][0]["label"].as_str()), (Some("team"), Some("word:payer"), Some("Payer")));
    // Agents have it at once.
    assert_eq!(server.graph.meanings().unwrap()[0].chosen.as_deref(), Some("word:payer"));
    let (status, refused) = server.api("meaning", Some(json!({ "word": "word:client", "meaning": "report:one" })));
    assert_eq!(status, 400, "{refused}");
    let (_, buyer) = server.api("thing?id=word%3Abuyer", None);
    assert_eq!(buyer["meaning_of"][0]["label"], "Client");
    assert_eq!(server.api("thing?id=report%3Aone", None).1["mixed"].as_array().unwrap().len(), 1);
    assert_eq!(server.api("meaning", Some(json!({ "word": "word:client", "meaning": null }))).0, 200);
    assert_eq!(word()["by"], "nobody");
}

#[test]
fn facts_are_shared_and_borrowed_only_as_shown() {
    let server = Server::start();
    let (_, teams) = server.api("teams", None);
    assert!(teams["problem"].as_str().unwrap().contains("whose facts these are") && teams["team"].is_null(), "{teams}");
    drop(server);

    // Two teams on one shared folder; the settings are read when it starts.
    let (ours, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let shared = tempfile::tempdir().unwrap();
    let open = |dir: &std::path::Path, name: &str, pack: &str| {
        let settings = format!("[team]\nname = {name:?}\nshared = {:?}\n", shared.path());
        std::fs::write(dir.join("teialo.toml"), settings + "[[source]]\nid = \"repo\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \".ontology\"\n")
            .unwrap();
        std::fs::create_dir(dir.join(".ontology")).unwrap();
        std::fs::write(dir.join(".ontology/pack.yaml"), pack).unwrap();
        let graph = Graph::new(Workspace::load(dir).unwrap(), MemoryStore::new());
        graph.sync(&Default::default()).unwrap();
        graph
    };
    let analytics = open(theirs.path(), "Analytics", &PACK.replace("concept:customer", "concept:churn").replace("Customer", "Churn"));
    analytics.publish(&analytics.plan_publication("repo", None, false).unwrap()).unwrap();
    let server = Server::over(open(ours.path(), "Finance", PACK), ours);

    let (_, teams) = server.api("teams", None);
    assert_eq!((teams["team"]["name"].as_str(), teams["offers"][0]["here"].as_str()), (Some("Finance"), Some("not borrowed")), "{teams}");
    let (_, plan) = server.api("publish", Some(json!({ "id": "repo" })));
    assert!(!shared.path().join("finance").exists(), "looking writes nothing");
    assert_eq!(server.api("publish", Some(json!({ "id": "repo", "agreed": "other" }))).0, 400);
    assert!(!shared.path().join("finance").exists(), "only what was shown is shared");
    assert_eq!(server.api("publish", Some(json!({ "id": "repo", "agreed": plan["sha256"] }))).0, 200);
    assert!(shared.path().join("finance/repo.jsonl").exists());

    let (_, loan) = server.api("borrow", Some(json!({ "id": "analytics/repo" })));
    assert_eq!(server.api("teams", None).1["offers"][0]["borrowed"], false);
    assert_eq!(server.api("borrow", Some(json!({ "id": "analytics/repo", "agreed": loan["sha256"] }))).0, 200);
    let (_, churn) = server.api("thing?id=concept%3Achurn", None);
    let source = &churn["properties"][0]["facts"][0]["sources"][0];
    assert_eq!((source["by"].as_str(), source["borrowed"].as_bool()), (Some("Analytics"), Some(true)), "{churn}");
    assert_eq!(server.api("teams", None).1["offers"][0]["here"], "borrowed");

    // What this team says of the borrowed fact, by its name among the teams.
    let said = |churn: &Json_| {
        churn["properties"].as_array().unwrap().iter().find(|p| p["predicate"] == "onto:definition").unwrap()["facts"][0]["feedback"][0].clone()
    };
    let fact = said(&churn);
    assert_eq!((fact["source"].as_str(), fact["own"].as_bool()), (Some("analytics/repo"), Some(false)), "{churn}");
    let with = |more: Json_| {
        let mut body = json!({ "source": fact["source"], "claim": fact["claim"] });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        Some(body)
    };
    assert_eq!(server.api("judge", with(json!({ "verdict": { "challenged": { "problem": "wrong", "reason": "" } } }))).0, 400);
    assert_eq!(server.api("judge", with(json!({ "verdict": { "challenged": { "problem": "wrong", "reason": "Too broad" } } }))).0, 200);
    assert_eq!(said(&server.api("thing?id=concept%3Achurn", None).1)["teams"][0]["challenge"]["reason"], "Too broad");
    assert_eq!(server.api("rate", with(json!({ "helped": true }))).0, 200);
    assert_eq!(server.api("rate", with(json!({ "helped": true, "source": "finance/repo" }))).0, 400, "not its own");
    let (_, teams) = server.api("teams", None);
    assert_eq!(server.api("send", Some(json!({ "agreed": "1:other" }))).0, 400);
    assert_eq!(server.api("send", Some(json!({ "agreed": teams["waiting"]["agreed"] }))).0, 200);
    assert_eq!(server.api("teams", None).1["waiting"]["facts"], json!({}));
    // The other team sees it.
    analytics.gather_feedback().unwrap();
    let impact = analytics.impact(true).unwrap();
    assert!(impact.facts[0].open() && impact.facts[0].teams[0].people.helped == 1, "{impact:?}");
}

#[test]
fn a_link_is_reviewed_side_by_side_with_the_chain_it_makes() {
    const WORDS: &str = r#"
types: [{ id: Word }, { id: List }]
behaviours: [{ section: Words, types: [Word], glossary: {} }, { section: Lists, types: [List], links: { terms_in: listed_in, same: same_as, close: close_to } }]
"#;
    let dir = tempfile::tempdir().unwrap();
    let mut config = "[[source]]\nid = \"repo\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \".ontology\"\n".to_string();
    std::fs::create_dir(dir.path().join(".ontology")).unwrap();
    std::fs::write(dir.path().join(".ontology/pack.yaml"), WORDS).unwrap();
    for (name, more) in [("sales", ""), ("finance", ""), ("group", ", relations: [{ predicate: same_as, target: 'sales:client' }]")] {
        config += &format!("\n[[source]]\nid = \"{name}\"\nlayer = \"central\"\nkind = \"pack\"\npath = \"{name}\"\n");
        std::fs::create_dir(dir.path().join(name)).unwrap();
        let label = if name == "group" { "Buyer" } else { "Client" };
        std::fs::write(dir.path().join(name).join("pack.yaml"), format!("entities: [{{ id: '{name}:client', type: Word, label: {label}{more} }}]\n")).unwrap();
    }
    std::fs::write(dir.path().join("teialo.toml"), config).unwrap();
    let graph = Graph::new(Workspace::load(dir.path()).unwrap(), MemoryStore::new());
    graph.sync(&Default::default()).unwrap();
    let server = Server::over(graph, dir);

    assert_eq!(server.api("home", None).1["linkable"], true);
    assert_eq!(server.api("suggest-links", Some(json!({}))).1["proposals"].as_array().unwrap().len(), 1);
    let (_, waiting) = server.api("proposals", None);
    let link = &waiting[0]["link"];
    assert_eq!((link["kind"].as_str(), link["same"]["terms"].as_array().unwrap().len()), (Some("close"), 3), "{waiting}");
    let decide = |more: Json_| {
        let mut body = json!({ "digest": waiting[0]["digest"], "accept": true });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        server.api("decide", Some(body))
    };
    let (status, refused) = decide(json!({ "link": "same" }));
    assert!(status == 400 && refused["error"].as_str().unwrap().contains("3 terms"), "{refused}");
    assert_eq!(decide(json!({ "link": "same", "seen": ["sales:client", "finance:client", "group:client"] })).0, 200);
    let (_, client) = server.api("thing?id=finance%3Aclient", None);
    let linked: Vec<_> = client["linked"].as_array().unwrap().iter().map(|l| l["term"]["id"].as_str().unwrap()).collect();
    assert_eq!(linked, ["sales:client", "group:client"]);
    assert_eq!(client["links"], json!([]), "a link is not said twice");
    let (_, all) = server.api("links", None);
    assert!(all.as_array().unwrap().len() == 2 && all[0]["confirmed"] == true, "{all}");
}
