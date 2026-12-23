# teialo-testkit

The test kit for [Teialo](https://github.com/buchochelliq-labs/teialo).

## For your own tests

Add it as a dev-dependency, with no features. It is the only one your tests
need: it re-exports the graph and what a claim is made of.

```toml
[dev-dependencies]
teialo-testkit = "0.1"
```

Build a graph in a few lines. It is kept in memory, reads no file, and its
clock is fixed, so what it answers is the same on every run.

```rust
use teialo_testkit::{Authority, Layer, assert_snapshot, graph};

#[test]
fn what_the_firm_agreed_wins() {
    let cases = graph()
        .source("firm", Layer::Repository, Authority::Reviewed)
        .is_a("matter:acme-v-globex", "Matter")
        .label("matter:acme-v-globex", "Acme v. Globex")
        .fact("matter:acme-v-globex", "court", "Chancery Division")
        .source("court-list", Layer::Central, Authority::Declared)
        .fact("matter:acme-v-globex", "court", "King's Bench Division")
        // Your pack: its types, predicates and what the types are for.
        .pack("legal-case", Layer::Central, include_str!("../packs/legal-case.yaml"))
        .build();

    assert_eq!(cases.value("matter:acme-v-globex", "court"), Some("Chancery Division".into()));
    assert_snapshot!("acme", cases.show_entity("matter:acme-v-globex"));
}
```

| | |
|---|---|
| `graph()` | `source`, `is_a`, `label`, `definition`, `fact`, `link`, `claim`, `pack`, `with` (your own `Source`), `priority`, `now`, then `build` |
| the fixture | a `Graph`: everything a host can ask. Also `value`, `values`, `label` |
| as text | `show_entity`, `show_context`, `show_search`, `show_overview`, `show_digest`, `show_wiki_page`, `show_wiki` |
| `assert_snapshot!(name, text)` | compares with `tests/snapshots/<name>.txt` in your crate |

Facts stated before any `source` belong to `team`, a reviewed source of the
repository layer. Where sources disagree, the one stated first wins, unless
`priority` says otherwise.

To write the snapshots, or write them again after a change you meant:

```sh
TEIALO_SNAPSHOT=write cargo test
```

Then read the difference in version control before you commit it. A snapshot
that differs fails the test with the first line that does.

[`examples/fixture-api`](https://github.com/buchochelliq-labs/teialo/tree/main/examples/fixture-api)
is a project whose tests use the kit this way.

## For Teialo's own tests

The features `sessions` and `llm` add what this repository's tests use, and
expect its `fixtures/`, `packs/`, `scenarios/` and `evals/` directories:
fixture workspaces on disk, sessions with the MCP server, scripted scenarios,
transcripts and replay, and episodes driven by a model with the eval runner,
its statistics and the judge's calibration.
