# teialo

The `teialo` command: a team ontology for coding agents. It syncs the team's facts (definitions, grains, standards, decisions and known issues, each with its
source), serves them to coding agents over MCP, and reviews the facts agents propose.

```sh
cargo install teialo   # installs the `teialo` command
teialo init --agents claude-code
teialo sync
```

Prebuilt binaries are on the
[GitHub releases](https://github.com/buchochelliq-labs/teialo/releases).
## As a library

A program can ask the graph directly, without the command or the MCP server:

```toml
teialo = { version = "0.1", default-features = false }
```

`teialo::Graph` answers search, entity, context and digest questions from the
program's own sources, with no files, async runtime, MCP or SQLite. See
[EMBEDDING.md](https://github.com/buchochelliq-labs/teialo/blob/main/docs/EMBEDDING.md).

See the [repository](https://github.com/buchochelliq-labs/teialo) for
documentation. Licensed under Apache-2.0.
