# teialo

The `teialo` command: a team ontology for dbt projects, grounded in
[OpenDataSuite](https://github.com/buchochelliq-labs/open-data-suite). It syncs the
team's facts (definitions, grains, standards, decisions and known issues, each with its
source), serves them to coding agents over MCP, and reviews the facts agents propose.

```sh
cargo install teialo   # installs the `teialo` command
teialo init --agents claude-code
teialo sync
```

Prebuilt binaries are on the
[GitHub releases](https://github.com/buchochelliq-labs/teialo/releases).
See the [repository](https://github.com/buchochelliq-labs/teialo) for
documentation. Licensed under Apache-2.0.
