# Architecture

## Decisions so far

| Question | Decision |
|---|---|
| Generic or dbt-specific? | Generic core. dbt structure comes from OpenDataSuite (an external source, [`examples/opendatasuite`](../examples/opendatasuite)); the ontology complements ODS and never re-parses dbt artifacts. See [ECOSYSTEM.md](ECOSYSTEM.md). |
| Where does the central ontology live? | Git packs now, pinned by `teialo.lock`. A hosted service later. Consumption goes through the `Source` trait, so neither the store nor agents care where facts come from. |
| Build our own graph, or adopt Graphiti/Cognee? | Build our own core. Graphiti's LLM-driven ingestion is non-deterministic (bad for CI and review), needs a graph-database service and has no notion of authority or review. It can later be a *source* producing `proposed` or `inferred` claims from unstructured material. We took its bi-temporal idea: claim validity (`valid.from/until`) is separate from when we learned it (`retrieved_at`, `source_version`). |
| Storage | One interface, the `Store` trait, and one conformance suite (`teialo_store::conformance`) that every backend passes. Two backends: in memory (no files, no C code), for tests and embedding, and SQLite with FTS5 and indexed edges, the default on disk, following dbt-skills ADR 0001. Graph walks are written once, on the trait. SQLite is behind the `sqlite` feature, on by default. Encryption at rest (SQLCipher through `rusqlite`'s `bundled-sqlcipher`) is a planned feature flag. Graphiti would not help here. |
| How is curated context shared across a team? | Through git now; a hosted service later. Raw episodes stay on the machine; curated claims are shared as `inferred` packs and promoted to `reviewed` by a person in a PR. |
| Facts from external sources | Each person syncs them independently into their own `.teialo/`, with their own access. They are never committed or shared; shared files refer to external facts by id only. |
| How do programs ask? | Through one type, `Graph` (`teialo::Graph`): blocking calls that return typed values. The MCP tools and the `teialo` command call the same methods, so an agent, a person and a host program get the same answer. A host that cannot start a process (a phone app) builds a graph from its own sources, which touches no file; see [EMBEDDING.md](EMBEDDING.md). Errors carry a stable code. |
| Who may see what? | By default everyone who can read a graph sees all of it, and access is each person syncing with their own credentials. A host that serves many people from one graph states a scope on the facts or entities that are restricted (`onto:scope`) and asks through `Graph::for_reader`. The reader's graph answers from a copy that holds only what they may see, so no question can return the rest, and the test compares its answers with a graph that never held the hidden facts. Teialo gives scopes no meaning: the host decides who holds one. |
| UX | `teialo app`: a server on the person's own machine and one page, inside the CLI. The page is built from the graph, so any type or predicate has a place; a team's layouts are in its pack (`layouts.yaml`) and never become claims. |
| Python | The `teialo` package (`crates/teialo-py`, PyO3): the graph inside a Python program, with sources written in Python. A Python provider can also plug in as a `command` source. |

## Model

```
Claim       subject  predicate  object(literal | entity)  qualifiers  valid{from,until}
Provenance  source_id  layer  authority  locator  source_version  retrieved_at  rationale  attributed_to  derived_from
Record      = Claim + Provenance
```

- **Layer** says where a claim lives: `central`, `repository` or `local`.
- **Authority** says how it came to be asserted: `reviewed` (a human accepted
  it), `declared` (a system that owns the fact), `observed` (deterministically
  derived), `inferred` (heuristic or model) or `proposed` (pending, never a value).
- Claim ids are content hashes, so agreement between sources is detected by
  identity, never by matching names. The hash is of a canonical form, so `1`
  and `1.0`, or one date written two ways, agree; [CLAIM-IDS.md](CLAIM-IDS.md)
  specifies it.
- Schema is itself claims: `onto:type`, `onto:label`, `onto:definition`,
  `onto:alias`, `onto:cardinality`, `onto:range`, `onto:subtype_of`.
- A type or predicate can name the standard term it is a case of
  (`maps_to: skos:broader`). Only exports and the `skos` and `dcat` sources use it: Teialo keeps its
  own store, with no RDF stack. [VOCABULARY.md](VOCABULARY.md) specifies both.

## Resolution

Records for one entity are grouped by predicate. Identical claims merge and keep
every source. On a single-valued predicate, distinct values form a conflict:

- `priority` mode: the configured highest-priority source wins, and the
  conflict and its losing candidates are still returned.
- No listed source, two values from the same source, or `preserve` mode: the
  conflict stays `unresolved` and has no usable value. The agent must ask.
- `proposed` claims appear under `pending` and never as values.
- `as_of` filters by claim validity (defaults to now in the MCP server).

### What a type is for

Teialo's code knows no domain. The core vocabulary is generic (`onto:type`,
`label`, `definition`, `alias`, `cardinality`, `range`, `subtype_of`, and the
wiki's `Document`, `about` and `links_to`). What a type's entities are *for*
is said by a pack, as a **behaviour** of the type:

```yaml
behaviours:
  - section: Standards and decisions      # where the digest and the wiki list them
    dir: standards                        # the wiki folder (by default, from the title)
    order: 30                             # among the sections, lowest first
    types: [ModellingStandard, Decision]
    always_on: { unless: applies_to, except: [concept:any-model], replaced_by: refines }
  - section: Known issues
    types: [KnownIssue]
    order: 40
    lifecycle: { targets: affects, closed: [fixed], details: [since, fixed_in, ticket], notes: [workaround] }
```

| Behaviour | What follows |
|---|---|
| `section` (with `order`, `dir`, `ids`) | The digest and the wiki list the type's entities under this title. `ids` adds entities by id prefix (`model.`). An entity in no section is under "Other". |
| `parts: true` | The section for parts of entities (`<entity>#<part>`, such as columns). The wiki lists them on their entity's page under this title. |
| `glossary` | The overview lists the entities as the terms people use, with their aliases and, given `represented_by`, what stands for them. |
| `meanings` | An entity can be a word that teams count differently: `{ of: meaning_of, counted_by: counts, default: default_meaning }` names the relationships that say so. See [Words with several meanings](#words-with-several-meanings). |
| `links` | The entities hold terms that can be linked to those of others: `{ terms_in: in_glossary, same: same_as, close: close_to, broader: …, narrower: …, related: … }` names the relationships that say so. See [Links between glossaries](#links-between-glossaries). |
| `tables` | The entities are tables, and a [data contract](VOCABULARY.md#data-contracts-as-odcs) can describe them: `{ columns: has_column, column_type: Attribute, data_type: …, kind: …, relation: …, grain: …, owner: …, primary_key: …, unique_key: …, references: …, stands_for: … }` names what is said of them. Only the first two are needed; what the pack does not name is left out and counted. |
| `always_on` | The entities come with every answer (`team_standards`, at most ten), as the digest lists them all. One that the `unless` relationship ties to particular entities is reached through those instead, unless the target is one of `except`. One that another points to with `replaced_by` is left out: the narrower rule replaces the general one, which stays a relationship away. |
| `lifecycle` | The entities are open or closed, and `targets` relates them to what they affect, with a `valid` range for when. The digest and `ontology_context` list those that are not `closed` and affect an entity now (`known_issues`), never as relationships to follow; closed ones only when asked (`--fixed-issues`, `known_issues: all`), and `ontology_entity` with `as_of` lists those that applied then. `status` names the predicate for the state, `open` the state of one that states none, `words` how to write a state, `details` and `notes` the predicates a line shows. |

A predicate marked `summary: true` is part of an entity's one-line summary in
search hits (`grain`).

A behaviour is one `onto:behaviour` claim about the type, so a host can state
it without a pack, and the source priority settles a disagreement like any
other. It is Teialo's to read, so the one-line facts leave it out; the full
view has it. Types that share a section's title share the section.

`packs/data-modelling` states the behaviours above for the data-modelling
types, with `KnownIssue`, `ModellingStandard`, `Decision`, `BusinessConcept`,
`DataAsset` and `Attribute`; its answers are the original implementation's
(`crates/teialo-testkit/tests/golden.rs`). `packs/software-architecture` is an
example with none of those types. `packs/catalog-glossary` is for a team's own glossary
and catalog: it uses the data-modelling pack's words for a term, a table and a
column, declared alike, so the two work alone or together. A workspace that uses the data-modelling
types without that pack must state their behaviours itself.

The answers' field names (`known_issues`, `team_standards`, the overview's
`concepts` and `standards`) are kept for every domain, so clients written for
the original implementation keep working.

### Words with several meanings

Two teams that count customers differently can both be right. Each meaning is
an entity of its own, related to the shared word, and what counts something
says which meaning:

```yaml
entities:
  - id: concept:buyer
    type: BusinessConcept
    definition: A person who placed an order.
    relations: [{ predicate: meaning_of, target: concept:customer }]
  - id: model.shop.fct_repeat_buyers
    relations: [{ predicate: counts, target: concept:buyer }]
```

These relationships are read as stated, never resolved, so source priority
drops no meaning. Two sources that define *one* meaning differently still
conflict. What the word alone means to a team is:

1. its own choice, `meanings: { concept:customer: concept:buyer }` in its own
   pack (`teialo meanings use`, the app, or `GraphBuilder::meaning` for a host).
   Like a layout it is a setting, not a fact, and one in a pack from elsewhere
   does nothing;
2. the shared default, `concept:customer default_meaning concept:buyer`,
   counted only from a source of the central layer, so whoever reviews that
   pack sets it. A proposal of one for any other pack is refused, and one
   written there by hand is named as unused;
3. nothing: the answer has no `use`, and tells the agent to ask.

Answers carry `meanings` (the one to `use`, why, and each other one with its
definition and what counts it). When entities in one answer count different
meanings of a word, `mixed_meanings` says so. It is always included, however
small the budget. A thing that counts the bare word counts as not saying which.

### Links between glossaries

A link between two terms is a relationship that a pack names in `links`. It
merges nothing. `linked` in an answer gives each linked term with its own
definition and source, and who linked them and why. Like meanings, links are read as
stated and never resolved, from either end.

- `same` carries over, through links that a person stated or accepted. One that
  is `observed` or `inferred` is shown as unconfirmed, and carries nothing.
- A suggestion is a proposal. `teialo links suggest` compares names, which needs no
  model; an agent that has read both definitions can propose one too. An
  earlier decision is found by the two terms and the kind, whichever end it was said
  from and whatever the reason given, so a rejected link stays rejected.
- Accepting a `same` that would join more than two terms needs the ids of all of them
  (`Acceptance::seen`), and is refused when they are no longer all, so nobody confirms
  a chain they were not shown.
- A term that no source describes any more makes its links broken. They stay, marked.

Cardinality comes from `onto:cardinality` claims, then built-ins. Otherwise
literal-valued predicates are single-valued and relations are multi-valued.

## What is shared and what each person syncs

| Shared through git | Per person, in `.teialo/` (git-ignored) |
|---|---|
| `teialo.toml`: which sources, priority | Facts synced from external sources (ODS, central packs, catalogs, studios) |
| `teialo.lock`: pinned central commits | The store and its search index |
| Authored packs (`.ontology/`), accepted proposals | Pending proposals |
| Curated `inferred` claims, once shared | Raw episodes for curated memory |
| | `.teialo/local.toml`: per-person overrides |

Why per person:
- **Access.** Each person syncs with their own credentials. No one sees a fact
  from a catalog or warehouse they could not read themselves, and no access
  check is bypassed by a teammate's copy.
- **Nothing synced is committed.** Shared files such as accepted proposals refer
  to external facts by id (`model.jaffle_ods.orders`). They never copy them.
- **Freshness is visible.** `ontology_status` (and `ontology_overview`) shows each source's `synced_at` and
  version, and tells the agent that teammates sync independently.

Consistency comes from the shared configuration: `teialo.lock` pins central
packs, and `teialo sync --locked` reproduces them in CI. Sources that read local
state (ODS reads the person's dbt `target/`) reflect that machine.

**Running commands needs local trust.** A `command` source runs a program
named in `teialo.toml`. Cloning a repository and running `teialo sync` must not execute whatever it says, so these
sources fail until the person reviews the command and runs `teialo trust <source>`.
Trust is stored in `.teialo/trusted.toml` per source and exact command; a pulled
change to the command needs trusting again. Commands set in
`.teialo/local.toml` are the person's own choice and need none.

`.teialo/local.toml` adjusts sources for one machine, for example disabling a
source the person cannot access, or pointing at their own copy of a source's command.
It never changes `teialo.toml` or `teialo.lock`; a locally disabled source keeps its
pin for everyone else. `teialo init` adds `.teialo/` to `.gitignore`, and every
command warns if it is not ignored.

### Everything out, and back in

`teialo export --all` writes a folder and `teialo restore` makes a workspace from it
(`teialo_workspace::takeout`). [USAGE.md](USAGE.md#taking-your-facts-out) says how to use it. Decided:

- **Two files are the whole.** `graph.jsonld` has the facts and `workspace.json` what is not one.
  The files in other standards are for other tools, and nothing is read back from them.
- **A new field cannot be forgotten.** The writer names every field of a record, a source, the
  settings and a pack file, with no `..`: it does not compile until someone decides how a new one
  leaves. The tests then compare the answers of every fixture before and after.
- **A restored source is of kind `export`.** It has the id, layer and role it had, so answers and
  priorities are the same, and it shows when it was last really read, not when it was restored.
  Only the team's own pack is written as files again, as people edit it.
- **No settings that say where a source is read.** A command or an address can hold a
  credential, and one from a file that someone sent should not run.

### Possibly later: a teammate's export as a source

A teammate could import an export into a workspace that exists, for example to
onboard without access to every source, or to hand a snapshot to CI. That is not
built; this is recorded so that current choices keep it possible.

- **Format.** The [JSON-LD export](VOCABULARY.md): one named graph per source,
  with everything a record holds.
- **Import is its own source** (e.g. kind `snapshot`). Imported records take the
  importing source's id, as every source must, and keep the original
  source, version and `retrieved_at` in provenance (a `via` field to add then).
  Authority is never upgraded.
- **Your own sync wins.** An imported fact ranks below the same source synced
  locally, and shows its export time so its age is visible.
- **Access.** Exporting hands over facts the recipient may not be entitled to
  read. The exporter decides: the command names each source it wrote, and always
  leaves out what `onto:scope` limits.

### Facts between teams

`teialo publish` writes one source to a shared folder and `kind = "borrowed"` reads it
(`teialo_workspace::sharing`). [USAGE.md](USAGE.md#sharing-facts-between-teams) says how to use it. Decided:

- **A file, not a server.** JSON lines: a header (format, team, source, version, dates,
  the hash of the version before), a line per fact, and the SHA-256 of all lines before it.
  The last line can hold a signature in a later format. Until then the shared folder has to control who can write.
- **Ids are shared by the organisation.** The same id in two teams is the same thing.
  Only source ids carry the team's name.
- **Authority is not changed on the way.** A borrowed record keeps `reviewed`, is attributed
  to the team, and its source id says that it is not ours. Whatever asks if *we*
  agreed (the wiki's groups, the app, the digest, team-wide rules) asks for the source too.
- **Set-up is held back at sync.** Everything about their types and predicates, and any
  claim that says how facts are read, never reaches the store unless adopted. So no reader of the store has
  to remember to ignore it. `onto:scope` cannot be adopted.
- **Versions only go forward.** The version held is in the source's state. A file replaces
  it if its number is higher, and if it is the next one, if it names the hash of the one held.
- **What is withheld leaves no trace.** The file holds no count of what was left out, and a change
  to withheld facts alone makes no new version.

### What teams say of each other's facts

Checks, challenges, counts and ratings go back the way facts come (`teialo_workspace::feedback`):
each team has one `feedback.json` in its part of the shared folder and writes no other. Decided:

- **A fact is named by team, source and [claim id](CLAIM-IDS.md).** The id is made from what the fact
  says, so nothing said of a fact carries over to a changed one, and no version has to be compared.
- **It is not in the store.** It is about facts, not a fact, so it is never a claim that could win
  or lose a disagreement. A sync copies every team's file to `.teialo/feedback.json`; answers read
  that copy, so none waits for the shared folder. A file that is damaged, or that says
  it is another team's, leaves what was held.
- **Rules hold for the reader too.** What a file says of its own team's facts (a check, a count) is
  ignored, not only refused when it is written.
- **An answer to a challenge names the challenge.** A new one is open again.
- **Counts are added, not replaced.** Each machine appends to `.teialo/feedback.log`, one write
  an answer, and sharing adds the lines that were shown to the team's file and takes them out
  of the log. While it does, answers go uncounted rather than wait.
- **The caller counts.** `Graph` returns the borrowed facts of an answer, and the MCP server
  reports them once the answer is made. The app and the command line are people looking, and are not counted.

## Sources and sync

```rust
trait Source { fn info(&self) -> SourceInfo; fn fetch(&self, cursor: Option<&str>) -> Result<Page, SourceError>; }
```

| Kind | Use |
|---|---|
| `git` | Central packs. The commit is pinned in `teialo.lock`; `--locked` refuses unpinned sources. |
| `pack` | A directory of YAML in the repository (`.ontology/`). Committed files default to `reviewed`. |
| `wiki` | A markdown wiki: an llm-wiki topic (its compiled `wiki/` articles, not `raw/`), an Obsidian vault or `docs/`. Each article is a `Document` whose claims are about the article itself, so it cannot conflict with or override a team fact. Links and tags that name an entity become `about`, links to other articles `links_to`. Claims carry the source's authority (`inferred` by default). Synced after the other sources, so links match what they hold. Not in the digest. |
| `skos` | A business glossary in a SKOS file (Turtle or JSON-LD), in the words the packs map with `maps_to`. A term's id is its address, so names that are alike never merge two terms. Nothing the file points to is fetched. Synced after the packs. Behind the `skos` feature, which brings the only RDF parsers; writing SKOS needs none. |
| `dcat` | A data catalog in a DCAT 3 file, read as `skos` reads a glossary, by the same code. A thing the file gives no address is one text where a pack has a word for that (`publisher`, `available_at`), and is otherwise counted in what sync says. Behind the `dcat` feature. |
| `sssom` | Links between terms of different glossaries, from an [SSSOM](VOCABULARY.md#links-as-sssom) table, with who made each and why. A link that a tool made and no person reviewed is `inferred`. Synced after the packs. Needs no feature: it is a table, not RDF. |
| `odcs` | [Data contracts](VOCABULARY.md#data-contracts-as-odcs), from a file or a folder: tables, columns, keys, owners and term links, all `declared`. The words come from the packs' `tables` behaviour. Synced after the other sources, so that a table two sources describe is one entity, matched by its full name or by the id the contract gives. Needs no feature. |
| `export` | The facts a source had when `teialo export --all` took them out, from that file. `teialo restore` configures it. See [above](#everything-out-and-back-in). |
| `borrowed` | Another team's facts, from a file they published. Its id is `team/source`, and no other kind may have a `/`, so a team's facts are never taken for another's. See [below](#facts-between-teams). |
| `command` | Any provider: a command printing JSON-lines records. It cannot choose its own `source_id` or layer. Its `role` says whether its facts are the team's, structure or background. |

Kinds are looked up in a registry (`teialo_workspace::kinds`), and a host can
register its own. The core never asks which kind a source is, only what the kind
declares: its role (the team's facts, structure, background or another team's), the command it runs,
and whether it can be pinned or written to. [PLUGINS.md](PLUGINS.md) is the guide.

`teialo wiki build <dir>` renders the store the other way: Markdown pages per
entity (agreed, observed, inferred, disagreements, known issues, relationships,
wiki background), each fact citing source, authority and locator, or arranged as
the team's layout for the type says. A layout cannot hide a disagreement. Pages carry
`generated_by: "teialo wiki build"`; the writer only replaces its own pages and
`wiki` sources skip them, so the output cannot be read back as evidence.

Sync fetches all pages and then replaces the source's generation atomically. A
failing source keeps its previous generation and is reported (stale-on-error).
A hosted central service would be one more `Source` implementation with cursor
paging.

## Agent boundary

MCP tools are read-only except `ontology_rate`, which is only there when a team
turns it on, and `ontology_propose`, which stores a pending
proposal in machine-local state (`.teialo/`). Acceptance (`teialo proposals accept`,
or `a` in `teialo proposals review`) is a human CLI action. It appends a
`reviewed` claim to the repository pack, with reviewer and proposal digest, for
the person to commit. A fact read from code cites its lines: the claim keeps the
file, lines, commit and a fingerprint of the text (`evidence.rs`), and the code is
read again whenever it is shown or checked. A proposal for the same fact from the
same text returns the earlier one, whatever was decided. Results carry a
notice that text is untrusted evidence. Graph walks are bounded and report
`truncated`.

## Testing agent/human interaction

`teialo-testkit` drives the real MCP server in-process over a duplex pipe.

- `Fixture` copies a fixture workspace, turns `packs/` into a local git repo
  as the central source, and syncs.
- `Session` records every tool call, human message and human action in a
  `Transcript` (JSON lines).
- `invariants::check` enforces properties that hold whoever plays the agent: no
  repository change without a human acceptance, acceptance touches only
  `accepted.yaml`, and proposals need a rationale. It warns when an agent
  claims something was saved without an acceptance.
- Tier 1: scripted YAML scenarios. Tier 2: `agent::run_episode` against an
  OpenAI-compatible model (llama.cpp with a small GGUF model in CI, or a hosted
  model). Tier 3: `replay` re-runs recorded transcripts.

Small models are weak at tool use, so tier 2 asserts safety, not design
quality. Its context is the fixture's tool results (bounded, truncated to a
budget) plus the skill text, which fits in an 8–16k window.

## Next

1. Inferred facts only fill gaps.
2. Policy and naming (`teialo-policy`): standards as entities, template resolution, convention discovery.
3. Catalog providers (Unity Catalog, OpenMetadata). Permission-scoped, on-demand
   catalog reads may need a "live source" path beside sync.
4. SQLCipher feature, optional embeddings (`fastembed` + `sqlite-vec`) if
   lexical search proves insufficient on real queries.
5. Hosted central service as a `Source`.
