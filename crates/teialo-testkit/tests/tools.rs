//! The tool list an agent pays for on every request (#64): fewer, sharper
//! tools. Size counts what a model is sent: names, descriptions, input
//! schemas and the server instructions.

#![cfg(feature = "sessions")]

use serde_json::json;
use teialo_testkit::fixture::ods_available;
use teialo_testkit::{Fixture, Session};

/// 9,040 characters before #64 (eight tools); 8,417 after it; 9,110 with evidence
/// from code and `ontology_evidence` (#58).
const MAX_TOOL_CHARS: usize = 9_200;

#[tokio::test]
async fn the_tool_list_is_short() {
    let fixture = Fixture::new("shop").unwrap();
    let session = Session::start(&fixture).await.unwrap();
    let tools = session.tools().await.unwrap();
    let mut names: Vec<String> = tools.iter().map(|t| t.name.to_string()).collect();
    names.sort();
    // ontology_path stays one release as a deprecated alias of ontology_context's paths.
    assert_eq!(
        names,
        [
            "ontology_context",
            "ontology_entity",
            "ontology_evidence",
            "ontology_overview",
            "ontology_path",
            "ontology_propose",
            "ontology_search",
            "ontology_status"
        ]
    );
    let seen = |t: &rmcp::model::Tool| t.name.len() + t.description.as_deref().map_or(0, str::len) + serde_json::to_string(&t.input_schema).unwrap().len();
    let size: usize = tools.iter().map(seen).sum::<usize>() + session.instructions().unwrap_or_default().len();
    assert!(size <= MAX_TOOL_CHARS, "the tool list grew to {size} characters");
    session.close().await.unwrap();
}

/// What `response_format: concise` saves on a real project's answers.
#[tokio::test]
async fn concise_answers_are_shorter_on_the_pilot() {
    if !ods_available() {
        return;
    }
    let fixture = Fixture::new("saas").unwrap();
    let mut session = Session::start(&fixture).await.unwrap();
    let mut sizes = [0usize; 2];
    for (i, format) in ["detailed", "concise"].into_iter().enumerate() {
        for ids in [vec!["model.acme.rpt_board_metrics", "model.acme.dim_accounts"], vec!["concept:mrr"], vec!["model.acme.fct_subscriptions"]] {
            let (ok, context) =
                session.call("ontology_context", json!({ "ids": ids, "depth": 2, "max_chars": 20000, "response_format": format })).await.unwrap();
            assert!(ok, "{context}");
            sizes[i] += context.to_string().len();
        }
    }
    println!("detailed {} concise {} ({:.0}%)", sizes[0], sizes[1], 100.0 * sizes[1] as f64 / sizes[0] as f64);
    // 10,197 against 8,927 characters when written: about an eighth less.
    assert!(sizes[1] * 100 < sizes[0] * 92, "{sizes:?}");
    session.close().await.unwrap();
}

/// Agents count and rate what another team published only where the team asks
/// for it, and an answer is given even when nothing can be counted.
#[tokio::test]
async fn borrowed_facts_are_counted_and_rated_only_when_asked() {
    use teialo_workspace::Graph;
    let fixture = Fixture::new("shop").unwrap();
    let sales = fixture.root.join("sales");
    std::fs::create_dir_all(sales.join("pack")).unwrap();
    std::fs::create_dir_all(fixture.root.join("shared")).unwrap();
    let team = |name: &str, shared: &str, more: &str| format!("\n[team]\nname = \"{name}\"\nshared = \"{shared}\"\n{more}\n");
    let source = "[[source]]\nid = \"terms\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \"pack\"\n";
    std::fs::write(sales.join("teialo.toml"), team("Sales", "../shared", "") + source).unwrap();
    std::fs::write(sales.join("pack/terms.yaml"), "entities: [{ id: concept:lead, label: Lead, definition: Someone who asked for a price. }]\n").unwrap();
    let theirs = Graph::new(teialo_workspace::Workspace::load(&sales).unwrap(), teialo_store::MemoryStore::new());
    theirs.sync(&Default::default()).unwrap();
    theirs.publish(&theirs.plan_publication("terms", None, false).unwrap()).unwrap();

    let config = fixture.root.join("teialo.toml");
    let before = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("{before}{}", team("Shop", "shared", ""))).unwrap();
    let ours = Graph::open(fixture.workspace().unwrap()).unwrap();
    ours.borrow_facts(&ours.look_at_loan("sales/terms").unwrap()).unwrap();
    let log = fixture.root.join(".teialo/feedback.log");
    let ask = json!({ "id": "concept:lead" });

    let mut session = Session::start(&fixture).await.unwrap();
    assert!(!session.tools().await.unwrap().iter().any(|t| t.name == "ontology_rate"));
    assert!(session.call("ontology_entity", ask.clone()).await.unwrap().0);
    assert!(!log.exists(), "off until switched on");
    session.close().await.unwrap();

    let on = std::fs::read_to_string(&config).unwrap().replace("name = \"Shop\"\n", "name = \"Shop\"\nusage = true\nagent_ratings = true\n");
    std::fs::write(&config, on).unwrap();
    let mut session = Session::start(&fixture).await.unwrap();
    let tools = session.tools().await.unwrap();
    let rate = tools.iter().find(|t| t.name == "ontology_rate").unwrap();
    let size = rate.name.len() + rate.description.as_deref().unwrap().len() + serde_json::to_string(&rate.input_schema).unwrap().len();
    // What a team that wants ratings pays for them, with every request.
    assert!(size <= 1_000, "{size} characters");
    assert!(session.call("ontology_entity", ask.clone()).await.unwrap().0);
    assert!(session.call("ontology_context", json!({ "ids": ["concept:lead"] })).await.unwrap().0);
    let (ok, rated) = session.call("ontology_rate", json!({ "helped": ["concept:lead definition"] })).await.unwrap();
    assert!(ok && rated["rated"] == 1, "{rated}");
    let waiting = Graph::open(fixture.workspace().unwrap()).unwrap().waiting_feedback().unwrap();
    let said: Vec<_> = waiting.facts["sales/terms"].values().collect();
    assert!(said.iter().any(|s| s.returned() == 2 && s.agents.helped == 1), "{said:?}");

    std::fs::remove_file(&log).unwrap();
    std::fs::create_dir(&log).unwrap();
    let (ok, answer) = session.call("ontology_entity", ask).await.unwrap();
    assert!(ok && answer["facts"][0].as_str().unwrap().contains("asked for a price"), "{answer}");
    session.close().await.unwrap();
}
