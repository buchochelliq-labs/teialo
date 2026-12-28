# teialo (Python)

Python bindings for [Teialo](https://github.com/buchochelliq-labs/teialo): a
team's facts, each with its source, as a graph your program can ask. The graph
runs inside your process; there is no server.

```sh
pip install teialo
```

```python
import teialo

cases = teialo.Graph(
    [
        # What the firm agreed. Given first, so it wins where sources disagree.
        teialo.Claims("firm", layer="repository", authority="reviewed", claims=[
            teialo.is_a("matter:acme-v-globex", "Matter"),
            teialo.label("matter:acme-v-globex", "Acme v. Globex"),
            teialo.fact("matter:acme-v-globex", "court", "Chancery Division"),
            teialo.link("matter:acme-v-globex", "client", "party:acme"),
        ]),
        # What the court's list says.
        teialo.Claims("court-list", layer="central", claims=[
            teialo.fact("matter:acme-v-globex", "court", "King's Bench Division"),
        ]),
        # Your pack: types, predicates, and what the types are for.
        teialo.Pack("legal-case", yaml=open("legal-case.yaml").read()),
    ]
)

cases.value("matter:acme-v-globex", "court")      # 'Chancery Division'
cases.entity("matter:acme-v-globex")["facts"]     # each fact with its source
cases.context(["matter:acme-v-globex"])           # several entities and what relates them
cases.search("globex")
print(cases.digest())                             # Markdown for an agent's prompt
```

## Sources

| | |
|---|---|
| `Claims(id, layer=, authority=, claims=)` | Claims your program already holds |
| `Pack(id, yaml=)` or `Pack(id, path=)` | A pack's YAML, or the directory it is in. `authority=` goes with `yaml=`; a directory gives it in its `pack.toml` |
| your own object | Anything with `id`, `layer` and a `fetch()` that gives claims. It is asked again at every `graph.sync()` |

A claim is a dict: `subject`, `predicate`, and `value` (text, a number, true
or false) or `entity` (the id it relates to). `fact`, `link`, `is_a`, `label`
and `definition` write one. It may also give `valid_from`, `valid_until`,
`qualifiers`, and its own `authority`, `rationale` and `locator`.

```python
class Docket:
    id, layer = "docket", "central"

    def fetch(self):
        for row in my_database.hearings():
            yield teialo.fact(row.matter, "next_hearing", row.date)

cases = teialo.Graph([Docket()])
my_database.add_hearing(...)
cases.sync()          # asks Docket.fetch() again
```

## Asking

`status`, `overview`, `search`, `entity`, `context`, `path`, `view`, `value`,
`values`, `neighbors`, `digest`, `wiki_pages`,
`export_jsonld`, `export_skos`, `export_dcat`, `export_odcs`, `export_sssom`, `take_out`, `links`, `suggest_links`, and for proposals `propose`,
`pending_proposals`, `accept_proposal` and `reject_proposal`; for facts read from
code `cited` and `confirm_cited`. The requests and
answers are those of Teialo's MCP tools: keyword arguments in, dicts and lists
out.

`graph.take_out(folder)` writes everything to a folder that you can read without
Teialo, and `Graph.restore(folder, root)` makes a workspace from it.

`Graph.open(path)` reads a workspace directory (one with `teialo.toml`), as
the `teialo` command does.

`graph.for_reader(scopes)` is the same graph as a reader may see it: a fact
that names scopes is shown to a reader who holds all of them.

`Graph(..., now="2025-01-01T00:00:00Z")` fixes the graph's clock, so a test's
answers are the same on every run.

An error is a `teialo.TeialoError`; its `code` names the kind
(`invalid_request`, `config`, `source_unavailable`, `source_denied`,
`source_invalid`, `store`, `io`).

A graph can be shared between threads. Calls do not hold Python's lock while
the graph works.

## Building from source

```sh
pip install maturin
maturin develop            # in crates/teialo-py
pytest
```
