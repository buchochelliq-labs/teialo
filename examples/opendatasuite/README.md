# A dbt project through OpenDataSuite

[OpenDataSuite](https://github.com/buchochelliq-labs/open-data-suite) (ODS) reads
a dbt project and works out its columns, keys and relationships, each with its
evidence. These files connect it to Teialo from the outside, as any plugin would.

| File | |
|---|---|
| `ods_source.py` | A `command` source: ODS's result as Teialo records |
| `agents.toml`, `SKILL.md` | An agent extension: ODS's MCP server and when to use it |

## The source

Install ODS (`pip install opendatasuite`), copy `ods_source.py` into your
repository, for example to `tools/`, and add to `teialo.toml`:

```toml
[[source]]
id = "dbt"
layer = "repository"
kind = "command"
command = ["python3", "tools/ods_source.py"]
role = "structure"
```

Each person then runs `teialo trust dbt` once, and `teialo sync`. Trust covers the
command line, not the script's contents, so review changes to the script as you
would any other code.

`role = "structure"` keeps the project's columns and keys out of the digest and out
of agents' default answers, which would otherwise fill up with them.

Options go in `command`: `--project-dir` and `--target-dir` (relative to the workspace
root), `--infer` (keys guessed from names, as `inferred`) and `--ods` (the executable).

## Coming from `kind = "ods"`

Earlier versions had this source built in. Replace it, keeping the `id`:

| Before | Now |
|---|---|
| `kind = "ods"` | `kind = "command"`, `role = "structure"` and the `command` above |
| `project_dir`, `target_dir`, `infer = true` | `--project-dir`, `--target-dir`, `--infer` in `command` |
| `command = ["/path/to/ods"]` | `"--ods", "/path/to/ods"` in `command` |
| `project_dir` or `target_dir` in `.teialo/local.toml` | the whole `command` there |

The facts, their ids and their provenance are the same.

## The agents

```sh
teialo init --agents claude-code,copilot --extension path/to/agents.toml
```

adds the `ods` MCP server, the skill and a short pointer next to Teialo's own.
