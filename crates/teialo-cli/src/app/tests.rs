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
    dir: tempfile::TempDir,
    _runtime: tokio::runtime::Runtime,
}

impl Server {
    fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("teialo.toml"), "[[source]]\nid = \"repo\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \".ontology\"\n").unwrap();
        std::fs::create_dir(dir.path().join(".ontology")).unwrap();
        std::fs::write(dir.path().join(".ontology/pack.yaml"), PACK).unwrap();
        let graph = Graph::new(Workspace::load(dir.path()).unwrap(), MemoryStore::new());
        graph.sync(&Default::default()).unwrap();
        graph
            .propose(ProposalRequest {
                subject: "concept:customer".into(),
                predicate: "note".into(),
                object: Object::Literal("From an agent".into()),
                qualifiers: Default::default(),
                valid: Default::default(),
                rationale: "It was said".into(),
            })
            .unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        runtime.spawn(async move { axum::serve(listener, router(graph, "Ada".into(), "k3y".into(), port)).await });
        Self { port, dir, _runtime: runtime }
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
