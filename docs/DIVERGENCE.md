# Divergence from open-data-suite-ontology

Teialo starts from the implementation in
[open-data-suite-ontology](https://github.com/buchochelliq-labs/open-data-suite-ontology)
at `a2c649d` (its `main` on 2026-12-04), imported with its history. That
repository is not changed. Teialo diverges only where its architecture
requires it, and this file records each divergence, so that OpenDataSuite can
move onto Teialo later.

| Area | open-data-suite-ontology | Teialo | Why | Issue |
|---|---|---|---|---|
| Crates | `onto-core`, `onto-store`, `onto-workspace`, `onto-mcp`, `onto-testkit`, `onto-ods`, `onto-cli` | `teialo-core`, `teialo-store`, `teialo-workspace`, `teialo-mcp`, `teialo-testkit`, `teialo` | The new name. Versions restart at 0.1.0. The `onto-*` crates on crates.io belong to ODS and are left as they are. | #3 |
| Command | `onto` | `teialo` | The new name. It has no shorter alias: one can be added later, and one taken away would break scripts. | #3 |
| Config and lock | `onto.toml`, `onto.lock` | `teialo.toml`, `teialo.lock` | The new name. Teialo does not read the old names: a project that moves over renames the two files and `.onto/` once. | #3 |
| Machine-local state | `.onto/` | `.teialo/` | The new name. | #3 |
| Environment variables | `ONTO_*` | `TEIALO_*` | The new name. | #3 |
| MCP server and plugin name | `onto` | `teialo` | The new name. Claude Code's tool prefix follows: `mcp__teialo__…`. | #3 |
| Agent instruction markers | `<!-- onto:begin -->` / `<!-- onto:end -->` in `AGENTS.md` and `CLAUDE.md` | `<!-- teialo:begin -->` / `<!-- teialo:end -->` | The new name. | #3 |
| Generated wiki pages | `generated_by: "onto wiki build"` | `generated_by: "teialo wiki build"` | The new name. A `wiki` source skips pages from either, so ODS's generated wiki is never read back as evidence. | #3 |
| Storage | `Store`, a concrete SQLite type | `Store`, a trait, with `SqliteStore` (feature `sqlite`, on by default) and `MemoryStore`. `Workspace::open_store` returns `Box<dyn Store>`, functions take `&dyn Store`, and `StoreError::Sqlite` is now `StoreError::Backend`. The database file is unchanged. | Open backends, and use in-process without files. | #4 |
| Source kinds | A closed enum, `SourceKind`, matched throughout | A registry, `SourceKinds`, of `SourceKind` implementations (`Workspace::load_with`). `SourceConfig` has `kind: String` and `settings`. `teialo.toml` is unchanged. | Sources can be added without changing Teialo. | #5 |
| `command` output | JSON-lines records | The same, with an optional first line giving the protocol and snapshot version | A documented, versioned format for plugins in other languages. | #5 |
| `onto-ods` | A crate in the core workspace, source kind `ods` | Not in Teialo. `examples/opendatasuite/ods_source.py` gives the same facts through a `command` source with `role = "structure"`. | The core does not depend on ODS; ODS provides the source when it adopts Teialo. | #6 |
| Agent setup for ODS | `onto init --agents` adds ODS's MCP server in a dbt project; the grounding skill, the MCP server's texts and the Claude Code plugin name ODS | An extension file adds it (`--extension examples/opendatasuite/agents.toml`), with a skill of its own. The rest speaks of structure another tool serves. | The same setup for any tool. | #6 |
| Data-modelling vocabulary | In the code: `ModellingStandard` and `Decision` are listed with every answer, `KnownIssue` has a lifecycle, and the digest and the wiki have fixed sections (Concepts, Models, Standards, Known issues). The pack is `packs/core`. | In a pack. A type's `behaviours` say its section, whether it comes with every answer and whether it has a lifecycle; the code knows no type. The pack is `packs/data-modelling`, and its answers are the same (`teialo-testkit/tests/golden.rs`), but for three sentences that named dbt, columns or grain. A workspace must load that pack, or state the behaviours itself. | The core serves any domain. | #7 |
| Test kit | `onto-testkit` is for the repository's own tests: fixture workspaces on disk, sessions with the MCP server, scenarios, episodes. Every fixture is a dbt project or uses data-modelling types. | The same, behind the features `sessions` and `llm`. Without features it is a fixture API for another project's tests: `graph()` builds a graph in memory with a fixed clock, and `assert_snapshot!` keeps its answers in files. It is published. `fixtures/architecture`, a scenario and three eval tasks use no dbt project. The jaffle, saas, tuva, shop and wide fixtures and their tasks and recordings are still here: Teialo's golden files and replay tests are made from them. | Other projects test against Teialo with one dev-dependency. | #8 |
| Python | None. A Python provider is a `command` source. | The `teialo` package on PyPI (`crates/teialo-py`, PyO3, one wheel for Python 3.9 on): `Graph` with every question a host can ask, and sources written in Python. | A Python program has Teialo inside it, with no server and no second process. | #3 |
| Claim ids | The SHA-256 of the claim's JSON as written. Validity is compared as text. | `v1:` and the SHA-256 of a canonical form ([CLAIM-IDS.md](CLAIM-IDS.md)). Validity is compared as moments, and a date that cannot be read is refused. An existing store gets the new ids when it is opened; proposals keep theirs. | Sources that agreed were reported as disagreeing when one wrote `1` and the other `1.0`. | #49 |

## Kept on purpose

These names are data or API, not branding, so they stay as they are:

- **The `onto:` vocabulary namespace** (`onto:label`, `onto:type`, …). Claim ids
  are content hashes that include the predicate, so renaming it would change
  every id and break agreement with packs written for ODS.
- **The `ontology_*` MCP tools** (`ontology_context`, `ontology_entity`, …). They
  describe what the tools do, and the recorded evaluation conversations replay
  against them.
- **`.ontology/` pack folders and the `ontology-grounding` skill.**
