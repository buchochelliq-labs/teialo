# Writing a source

A source gives Teialo facts from somewhere: a catalog, a wiki, a database, an
app's own records. There are two ways to add one:

| | A command | A Rust kind |
|---|---|---|
| Written in | Any language | Rust |
| Runs | As its own process | Inside the program that embeds Teialo |
| Use it with | The `teialo` command, or any host | Your own host only: the stock `teialo` command has just the built-in kinds |
| Configured as | `kind = "command"` | `kind = "<your name>"`, with your own settings |

## What sync guarantees

These hold for every source, whatever its code does:

- **Identity.** A source's id and layer come from `teialo.toml`. A command has no
  way to state them, and a record from a Rust kind that names another source or
  layer fails the sync.
- **Whole generations.** A source's records are replaced together, after the last
  one has arrived. When a sync fails, the previous generation stays and the other
  sources still sync.
- **Trust.** A command named in `teialo.toml` runs only after this person has
  allowed that exact command with `teialo trust <source>`. For a Rust kind this
  covers the command it reports: see `command()` below.

The rest is up to the source:

- **State the authority honestly.** `declared` when the system owns the fact,
  `observed` when it was derived deterministically, `inferred` for a heuristic or
  a model. Never `reviewed`, unless a person did review it.
- **Give a locator**, so a reader can find the fact in the original.
- **Use stable ids.** Sources agree by using the same subject and predicate, never
  by similar names.
- **Send everything, every time.** What a sync leaves out is gone.

## A command

```toml
[[source]]
id = "catalog"
layer = "repository"
kind = "command"
command = ["python", "export.py"]
authority = "declared"      # for records that give none; default: observed
role = "structure"          # what the facts are to readers; default: team
```

| `role` | For |
|---|---|
| `team` | The team's own facts. |
| `structure` | What another tool serves in full, such as a project's columns and keys. Left out of the digest and, by default, of agents' answers. |
| `background` | Prose about the facts. Not in the digest, and synced after the other sources. |

[`examples/opendatasuite`](../examples/opendatasuite) is a complete source in Python.

`teialo sync` runs the command in the workspace root and reads JSON lines from its
standard output. An exit code other than 0 fails the sync and shows standard error.

### Protocol 1

The first line may be a header. Without one, the output is protocol 1.

```json
{"protocol": 1, "version": "rev-7"}
```

| Field | |
|---|---|
| `protocol` | Required in a header. Teialo refuses a version it does not know. |
| `version` | The snapshot's version, such as a revision or an ETag. Default: a hash of the output. |

Every other line is one record. Blank lines are skipped, and an unknown field at
the top level of a header or record is an error.

```json
{"claim": {"subject": "table:orders", "predicate": "onto:label", "object": {"literal": "orders"}}, "locator": "catalog://main.shop.orders"}
{"claim": {"subject": "table:orders", "predicate": "owned_by", "object": {"entity": "team:sales"}, "valid": {"from": "2024-01-01"}}, "authority": "declared"}
```

| Field | |
|---|---|
| `claim.subject`, `claim.predicate` | Required. |
| `claim.object` | Required. `{"literal": <any JSON>}` or `{"entity": "<id>"}`. |
| `claim.qualifiers` | An object describing the statement itself, such as a relationship's cardinality. |
| `claim.valid` | `from` (inclusive) and `until` (exclusive), ISO 8601: `2026-01-31`, or `2026-01-31T09:00:00Z`. A record with a date that cannot be read stops the sync. |
| `authority` | `declared`, `observed`, `inferred` or `reviewed`. |
| `locator` | Where the fact is in the original. |
| `source_version` | This record's version, when it differs from the snapshot's. |
| `rationale` | Why the source says so. |

The command finds the protocol Teialo reads in the `TEIALO_PROTOCOL` environment
variable. A change that would break existing commands, or that an older Teialo would
misread, gets a new number.

## A Rust kind

Implement three traits and register the kind before loading the workspace:

```rust
let mut kinds = SourceKinds::default();   // or SourceKinds::empty() to allow only your own
kinds.register(GlossaryKind)?;
let workspace = Workspace::load_with(root, &kinds)?;
teialo_mcp::serve_stdio(workspace).await?;
```

- **`SourceKind`** names the kind and reads its settings when the workspace loads.
- **`ConfiguredSource`** holds those settings and opens the source at each sync.
- **`Source`** (in `teialo-core`) fetches the records, in one page or several.

The documentation of `teialo_workspace::kinds` has a complete small example, and
[`source_plugin.rs`](../crates/teialo-testkit/tests/source_plugin.rs) a larger one,
shaped like the OpenDataSuite source. Both are tested.

A `Page` can carry `notes`: what the person syncing should know, such as what was left out.

`ConfiguredSource` also has optional methods for what Teialo needs to know:

| Method | Default | Override it when |
|---|---|---|
| `role()` | `Team` | The facts are not the team's own: `Structure` for what another tool serves in full, `Background` for prose about the facts. |
| `command()` | none | The source runs a program named in its settings. Return the whole command; `open` is then called only once it is trusted. **Teialo cannot see a program you run without saying so.** |
| `after_vocabulary()` | `false` | It reads what the packs say of types and predicates, such as `maps_to`, and so has to be synced after them. |
| `after_sources()` | `false` | It looks up what the other sources describe, such as the table a contract is about, and so has to be synced after them. |
| `own_access()` | `true` | Everyone in the team has it in the repository, so it can be published to other teams without `--own-access`. |
| `lock_url()` | none | Its version can be pinned in `teialo.lock`. With `--locked`, `open` gets the pinned version. |
| `pack_dir()` | none | It is a pack directory that accepted proposals can be written to. |

`SourceKind::local_settings()` lists the settings a person may override in
`.teialo/local.toml`. One named `command` is then their own choice and needs no
trust, so do not use that name for anything else.

## Agent setup

A tool that agents should use next to Teialo, often the one behind a source, can have
its own MCP server, skill and instructions. An extension file names them, and
`teialo init` adds them to each agent's setup:

```sh
teialo init --agents claude-code,copilot --extension path/to/agents.toml
```

```toml
name = "catalog"                 # lowercase letters, digits and -; names the skill's folder
instructions = "For table owners, use the `catalog` MCP server."
skill = "SKILL.md"               # optional; relative to this file

[mcp_servers.catalog]            # optional; any number
command = "catalog"
args = ["mcp"]
```

| Agent | Gets |
|---|---|
| Claude Code | The servers in `.mcp.json`, the skill in `.claude/skills/<name>/`, the instructions in `CLAUDE.md` |
| Copilot | The servers in `.vscode/mcp.json` and in the modelling agent's tools, the skill in `.github/skills/<name>/`, the instructions in `.github/copilot-instructions.md` |
| Generic | The instructions and the servers' commands in `AGENTS.md` |

Give `--extension` once per file. Servers already configured are kept, and an
extension's parts stay when `teialo init` is run again without it. Agents start these
commands, so read an extension before you use it.
[`examples/opendatasuite/agents.toml`](../examples/opendatasuite/agents.toml) is one in
use.
