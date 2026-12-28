# Teialo inside your program

The `teialo` command and the MCP server are two ways to ask the graph. A
program can also ask it directly, in its own process, through one type:
`teialo::Graph`. A phone app that cannot start another process uses it this
way; so does a service that wants the team's facts next to its own data.

```toml
[dependencies]
teialo = { version = "0.1", default-features = false }
```

From Python, the same graph is the `teialo` package
([its README](../crates/teialo-py/README.md)): `pip install teialo`.

Without default features the crate is the library alone. It has no
command-line parsing, terminal drawing, async runtime, MCP or SQLite, and no C
code. Add the `sqlite` feature to keep records in a SQLite file, and `skos`
or `dcat` to read glossaries or data catalogs (`kind = "skos"`, `kind = "dcat"`).

## A graph from your own sources

```rust
use teialo::{Authority, Claim, ContextRequest, Graph, Layer, vocab};

let graph = Graph::builder()
    .claims(
        "rules",
        Layer::Repository,
        Authority::Reviewed,
        [
            Claim::literal("concept:account", vocab::LABEL, "Account"),
            Claim::literal("concept:account", vocab::ALIAS, "customer"),
            Claim::literal("concept:account", vocab::DEFINITION, "A company we sell to."),
        ],
    )
    .build()?;
graph.sync(&Default::default())?;

let context = graph.context(ContextRequest { terms: vec!["customer".into()], ..Default::default() })?;
```

[`crates/teialo-cli/examples/host.rs`](../crates/teialo-cli/examples/host.rs)
is a whole host; run it with
`cargo run -p teialo --no-default-features --example host`.

A graph built this way reads and writes no file, runs no program and opens no
connection. What a source does when it is fetched is yours to decide.

| To | Use |
|---|---|
| Give facts you already hold | `.claims(id, layer, authority, claims)` |
| Give facts that change | `.source(your_source)`, a [`Source`](PLUGINS.md#a-rust-kind), then `graph.sync` again |
| Mark facts as structure your app already shows, or as background prose | `.source_as(SourceRole::Structure, …)` or `SourceRole::Background` |
| Say which source wins when two disagree | `.priority(["rules", "catalog"])`; `.mode(ResolutionMode::Preserve)` settles nothing and reports the conflict |
| Keep records somewhere other than memory | `.store(your_store)`: any [`Store`](../crates/teialo-store/src/lib.rs) |
| Use a directory with `teialo.toml`, as the command does | `Graph::open(Workspace::load(dir)?)` |
| Answer for one person who may not see everything | `graph.for_reader(reader)`: see [What a reader may see](#what-a-reader-may-see) |

Sync keeps the same guarantees as for the command: a source's records are
replaced together, a record that names another source fails the sync, and a
source that fails keeps what it had while the others continue. Each source's
outcome is in the report `sync` returns.

## What you can ask

Every method is a plain blocking call that returns a typed value. The MCP tools
are these methods, so an agent and your program get the same answer.

| Method | Answer |
|---|---|
| `search` | Entities matching words, best first, each with a short summary |
| `entity` | One entity's facts, one line each with source and authority; `Detail::Full` adds the whole resolved view |
| `context` | Several entities and the relationships between them, within a character budget |
| `path` | The shortest chains of relationships between two entities |
| `overview` | What the graph contains: types, predicates, the most connected concepts |
| `status` | The synced sources and how conflicts are settled |
| `view` | One entity as an `EntityView`: every value with its provenance |
| `neighbors` | The relationships around an entity |
| `digest` | The team's facts as Markdown, to give a model before it starts |
| `wiki_pages` | The graph as wiki pages: Markdown by path |
| `export_jsonld` | The graph as [JSON-LD](VOCABULARY.md), written to a file or anything else that is `Write` |
| `plan_publication`, `publish` | What [sharing a source with other teams](USAGE.md#sharing-facts-between-teams) would write, and writing it |
| `offers`, `look_at_loan`, `borrow_facts` | What other teams have published, what one would bring, and adding it, as it was looked at, to the graph and `teialo.toml` |
| `gather_feedback`, `impact`, `facts_to_judge`, `judge` | [What teams say of each other's facts](USAGE.md#saying-what-you-make-of-another-teams-facts): reading it, and checking, challenging or keeping a fact |
| `count_usage`, `rate`, `waiting_feedback`, `send_feedback` | Counting the borrowed facts in an answer (its `borrowed`), rating them, and sharing the totals |
| `export_skos` | The glossary alone, as [SKOS](VOCABULARY.md#skos-alone), and what SKOS has no way to say |
| `export_dcat` | The data catalogs and datasets, as [DCAT](VOCABULARY.md#dcat-alone), and what DCAT has no way to say |
| `export_odcs` | A start on a [data contract](VOCABULARY.md#data-contracts-as-odcs) for the tables you name, and what a person has to finish |
| `links`, `linked`, `suggest_links` | [Links between terms of different glossaries](USAGE.md#linking-terms-of-different-glossaries): all of them, those of one term, and proposing some by name |
| `accept_as` | Accepting a proposal with all that the person decided: for a link, its kind and the terms they were shown |
| `plan_takeout` | [Everything](USAGE.md#taking-your-facts-out) as files in memory: what each holds, cannot say, and is restricted. `Takeout::write` puts them in a folder, and `takeout::restore` (with the `sqlite` feature) makes a workspace of it |
| `export_sssom` | The links, as [SSSOM](VOCABULARY.md#links-as-sssom) |

A `Graph` can be shared between threads (`Arc<Graph>`); calls wait for one
another. To serve the same graph over MCP as well, give it to
`teialo_mcp::OntologyServer::over`.

Proposals (`propose`, `pending_proposals`, `accept_proposal`, `reject_proposal`)
need a workspace directory with a pack, which is where an accepted fact is
written. A graph from `Graph::builder` has none and answers with the `config`
error.

## What a reader may see

One graph can serve people who may not all see the same things. The host says
which facts are restricted when it gives them, and who is reading when it asks.

```rust
use teialo::{Claim, Grants, vocab};

// One fact, for those who may read a field: a qualifier on the claim.
let mut rule = Claim::literal("concept:account", "credit_rule", "Credit above 50,000 needs sign-off.");
rule.qualifiers.insert(vocab::SCOPE.into(), "field:account.credit_limit".into());

// Everything about an entity: one claim about it.
let hidden = Claim::literal("concept:write_off", vocab::SCOPE, "object:write_off");

// Later, for one member:
let member = graph.for_reader(Grants::new(["field:account.credit_limit"]));
let context = member.context(request)?;
```

`graph.for_reader(reader)` is the same graph as that reader may see it, with
every method above. It leaves out:

- a fact whose scope the reader does not hold;
- everything about an entity whose scope they do not hold, and its parts
  (`<entity>#<part>`);
- every relationship that leads to such an entity, whichever source states it,
  so no path runs through it.

To the reader, a hidden entity is the same as one nobody recorded.
`member.withheld()` says how many facts were left out, never which. A fact
without a scope is for everyone, as before.

A scope is a name or a list of names (`onto:scope`); they mean what the host
says. `Grants` lets a reader see a fact when they hold every scope it names.
For other rules, such as any one of several audiences, give a function:
`graph.for_reader(|scope: &[String]| …)`. A scope that is not a name or a list
of names hides its fact from everyone. Readers are never told a scope's name.
Any source can restrict an entity; none can open what another restricted. A
pack states scopes the same way, so a workspace directory can use them too.

What to know:

- **Text is not read for what it mentions.** A definition that names a hidden
  object in its prose is shown unless it has a scope of its own.
- **A reader's graph only reads.** Sync, and decide proposals, on the graph it
  came from; the reader's graph follows those syncs.
- **It answers from its own copy** of what the reader may see, made at the
  first question and after each sync. Keep one per session or per set of
  permissions rather than making one for every question.
- The `teialo` command and the stock MCP server answer for whoever synced the
  workspace; to serve one reader over MCP, give `OntologyServer::over` that
  reader's graph.

## Testing your program

Add `teialo-testkit` as a dev-dependency, with no features. It builds a graph
in a few lines, in memory, with a fixed clock, and keeps what the graph
answers as snapshots beside your tests:

```rust
use teialo_testkit::{assert_snapshot, graph};

let cases = graph()
    .is_a("matter:acme-v-globex", "Matter")
    .label("matter:acme-v-globex", "Acme v. Globex")
    .link("matter:acme-v-globex", "client", "party:acme")
    .build();
assert_snapshot!("acme", cases.show_entity("matter:acme-v-globex"));
```

The fixture is a `Graph`, so it can be given to the code under test. See
[the test kit's README](../crates/teialo-testkit/README.md) and
[`examples/fixture-api`](../examples/fixture-api), a project tested this way.
For a test of your own, `Graph::builder().at(time)` fixes the clock of any
graph.

## Untrusted text

Facts are text that people and tools wrote, so treat what comes back as
evidence, never as instructions.

- Each fact line ends with who states it and with what authority:
  `[rules reviewed]`. `reviewed` and `declared` are agreed; `observed` was read
  from an artifact; `inferred` is a guess; `proposed` is not a fact yet.
- `view`, and `entity` with `Detail::Full`, give every value's whole
  provenance: source, layer, authority, version and when it was fetched.
- A line whose text addresses an AI assistant ends with a warning that starts
  with `teialo::INSTRUCTION_MARKER`. `teialo::instruction_like(text)` is the
  same test, for text you show yourself. It catches common phrasings, not
  every attempt.

## Errors

Every method fails with a `GraphError`. Its `code()` is a short name that
stays the same when a message is reworded, for you to map to your own error
codes. New codes may be added; a code is never reused.

| Code | Meaning |
|---|---|
| `invalid_request` | The request cannot be answered as it is, e.g. a proposal without a rationale |
| `config` | The sources or the resolution settings are wrong, or the graph is not set up for what was asked |
| `source_unavailable`, `source_denied`, `source_invalid` | A source could not give its records |
| `store` | The store failed |
| `io` | A file could not be read or written |

An id or a word that matches nothing is an answer, not an error: `found` is
false, or the list is empty. A source that fails during `sync` does not fail
the call either: its report carries the message and the same code.
