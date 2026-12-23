//! The fixture API as another project's tests use it, with no feature of the
//! kit turned on. `examples/fixture-api` is such a project.

use teialo_testkit::graph::{NOW, TEAM};
use teialo_testkit::{Authority, Layer, graph, snapshot};

fn shop() -> teialo_testkit::GraphFixture {
    graph()
        .is_a("service:shop", "Service")
        .label("service:shop", "Shop")
        .definition("service:shop", "Sells things.")
        .link("service:shop", "depends_on", "service:pay")
        .build()
}

#[test]
fn facts_with_no_source_named_are_the_teams_and_reviewed() {
    let shown = shop().show_entity("service:shop");
    assert!(shown.contains("depends_on → service:pay [team reviewed]"), "{shown}");
    let status = shop().status().unwrap();
    assert_eq!(status.sources.iter().map(|s| s.source_id.as_str()).collect::<Vec<_>>(), [TEAM]);
}

#[test]
fn the_source_stated_first_wins_unless_a_priority_says_otherwise() {
    let stated = || {
        graph()
            .source("ours", Layer::Repository, Authority::Reviewed)
            .fact("service:shop", "tier", "1")
            .source("theirs", Layer::Central, Authority::Declared)
            .fact("service:shop", "tier", "2")
    };
    assert_eq!(stated().build().value("service:shop", "tier"), Some("1".into()));
    assert_eq!(stated().priority(["theirs", "ours"]).build().value("service:shop", "tier"), Some("2".into()));
    // A source named again goes on where it was: it still comes first.
    let again = stated().source("ours", Layer::Repository, Authority::Reviewed).fact("service:shop", "owner", "storefront").build();
    assert_eq!(again.value("service:shop", "tier"), Some("1".into()));
    assert!(again.show_entity("service:shop").contains("owner: storefront [ours reviewed]"));
}

#[test]
fn every_answer_is_the_same_on_every_run() {
    let (one, two) = (shop(), shop());
    type Show = fn(&teialo_testkit::GraphFixture) -> String;
    let shows: [Show; 6] = [
        |g| g.show_entity("service:shop"),
        |g| g.show_context(&["service:shop"]),
        |g| g.show_digest(),
        |g| g.show_wiki(),
        |g| g.show_overview(),
        |g| g.show_search("sells"),
    ];
    for show in shows {
        assert_eq!(show(&one), show(&two));
    }
    let status = one.status().unwrap();
    assert_eq!(status.sources[0].synced_at, NOW, "the sync is at the fixture's time");
    assert_eq!(format!("{status:?}"), format!("{:?}", two.status().unwrap()));
}

#[test]
fn a_snapshot_that_differs_says_where_and_how_to_write_it() {
    let dir = std::env::temp_dir().join(format!("teialo-testkit-snapshot-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("shop.txt");
    let missing = snapshot::difference(&path, "one\ntwo").unwrap();
    assert!(missing.contains("there is no snapshot") && missing.contains("TEIALO_SNAPSHOT=write"), "{missing}");
    std::fs::write(&path, "one\ntwo\n").unwrap();
    assert_eq!(snapshot::difference(&path, "one\ntwo"), None, "a final line break is not a difference");
    let differs = snapshot::difference(&path, "one\nthree").unwrap();
    assert!(differs.contains("line 2 differs") && differs.contains("snapshot: two") && differs.contains("now:      three"), "{differs}");
    assert!(snapshot::difference(&path, "one").unwrap().contains("the answer ends here"));
    assert!(snapshot::difference(&path, "one\ntwo\nthree").unwrap().contains("the snapshot ends here"));
    // What is written compares as the same, an empty answer too.
    for answer in ["", "one", "one\n", "one\n\ntwo", "\n"] {
        let written = dir.join("written/answer.txt");
        snapshot::write(&written, answer);
        assert_eq!(snapshot::difference(&written, answer), None, "{answer:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
