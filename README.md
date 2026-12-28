# Teialo

A lightweight, provenance-preserving knowledge graph for LLM context.

Teialo merges facts from many sources into one graph and serves it to agents
and people. Every fact keeps where it came from, with what authority, and when
it holds. Where sources disagree, the disagreement stays visible instead of
being silently resolved. Agents can propose new facts; a person reviews them.

The same graph is read three ways:

- **Tools:** an MCP server and CLI for agents that search, look up and
  traverse the graph.
- **Digest:** a short, always-loaded summary of the agreed facts.
- **Wiki:** the graph rendered as browsable Markdown pages, for people and for
  LLMs to reason over.

## Why "Teialo"?

**Teialo** (say *tay-AH-lo*) joins two Portuguese words:

- **teia**: a web, as in *teia de aranha*, a spider's web. Many threads held
  together so that the whole is stronger than any one of them.
- **elo**: a link, as in one link in a chain.

That is the design. Teialo weaves facts from many sources into one web of
context, and every link in it can be followed back to its source. You can see
who asserted it, with what authority, and where sources disagree. People and
agents read the same web, through the wiki, the digest and the tools.

## No lock-in

Everything you put into Teialo, you can take out again, without asking anyone.
`teialo export --all` writes it to a folder: every fact with its source,
authority and dates, your team's choices, and the parts that fit in the open
standards for glossaries, data catalogs and contracts. It works offline and needs no account, and
it says what each file holds and cannot say. The [format is specified](docs/VOCABULARY.md),
so you can read it without Teialo, and `teialo restore` makes a
workspace from it that gives the same answers. Every change to Teialo is checked against
this promise: [the tests](.github/workflows/ci.yml) take workspaces out, read them with
another tool, and put them back.

## Design principles

**The graph**

1. **Every fact has provenance.** A claim is subject, predicate and object,
   plus its source, layer, authority, locator, source version and when it was
   retrieved. Nothing enters the graph without them.
2. **Authority is explicit.** `reviewed` (a person accepted it), `declared` (a
   system that owns the fact), `observed` (derived deterministically),
   `inferred` (heuristic or model) and `proposed` (pending, never a value).
   Inference is always labelled; missing evidence is uncertainty, not a guess.
3. **Disagreement stays visible.** Identical claims merge and keep every
   source. Conflicting values are returned with their candidates; when no
   configured priority settles them, they stay unresolved and the agent must
   ask.
4. **Identity by content.** Claim ids are content hashes, so agreement between
   sources is detected by identity, never by matching names.
5. **Time is part of a fact.** When a claim holds (`valid`) is kept apart from
   when we learned it (`retrieved_at`).
6. **The schema is data.** Types, labels, definitions, aliases and cardinality
   are claims too. Domain vocabulary comes from packs; the core is
   domain-neutral.

**Architecture**

7. **Lightweight first.** Runs in-process with an in-memory store, so the graph
   is a test fixture as easily as a production service.
8. **Open backends.** Storage sits behind one interface, and every backend
   passes the same conformance suite.
9. **Pluggable sources.** Knowledge comes in through source plugins. Sync, not
   the plugin, guarantees a source's identity and layer, and replaces its
   facts atomically; a failing source keeps its last good generation.
10. **Layers, shared through git.** Central, repository and local layers merge.
    Shared configuration and reviewed facts live in git; facts synced from
    external sources stay on each person's machine, read with their own access.

**Agents and people**

11. **Agents read and propose; people accept.** Agent tools are read-only
    except proposing. Acceptance is a human action that leaves a reviewable
    change.
12. **Text from sources is untrusted.** Instruction-like text is marked, and
    answers say that source text is evidence, not instructions.
13. **Bounded and cheap.** Traversals are bounded and report truncation;
    answers fit a budget. Fewer, sharper tools, and a digest so agents don't
    need to call tools for what everyone should know.
14. **One graph, several facets.** Tools, digest and wiki read the same
    records with the same labels. Generated output is deterministic,
    reviewable in a PR, marked as generated and never read back as evidence.

**How we decide**

15. **Measure before building.** Changes that claim to help agents are checked
    by evals with paired statistics, not by intuition.
16. **Cheap structure before heavy machinery.** Freshness, indexes and ranking
    come before embeddings, graph extraction and reasoners.

## Roadmap

### 1. Port from open-data-suite-ontology

Teialo starts from the existing implementation in
[open-data-suite-ontology](https://github.com/buchochelliq-labs/open-data-suite-ontology).
That repository is not changed: Teialo copies the implementation and diverges
only where the architecture above requires it. OpenDataSuite adopts Teialo
later, on its own schedule. Each divergence is recorded in
[docs/DIVERGENCE.md](docs/DIVERGENCE.md); how to install and use Teialo today
is in [docs/USAGE.md](docs/USAGE.md), how to add a source in
[docs/PLUGINS.md](docs/PLUGINS.md), and how to use Teialo inside your own
program in [docs/EMBEDDING.md](docs/EMBEDDING.md).

| # | Issue |
|---|---|
| [#2](https://github.com/buchochelliq-labs/teialo/issues/2) | Port the core from open-data-suite-ontology (umbrella) |
| [#3](https://github.com/buchochelliq-labs/teialo/issues/3) | Rename crates, binary and agent assets to Teialo |
| [#4](https://github.com/buchochelliq-labs/teialo/issues/4) | Storage interface with a conformance suite; in-memory and SQLite backends |
| [#5](https://github.com/buchochelliq-labs/teialo/issues/5) | Pluggable sources: a registry of source kinds |
| [#6](https://github.com/buchochelliq-labs/teialo/issues/6) | Leave the OpenDataSuite source out of the core |
| [#7](https://github.com/buchochelliq-labs/teialo/issues/7) | Domain-neutral core: move the data-modelling vocabulary into a pack |
| [#8](https://github.com/buchochelliq-labs/teialo/issues/8) | The test kit: a generic harness and a fixture API for other projects' tests |
| [#29](https://github.com/buchochelliq-labs/teialo/issues/29) | Bug: context answers list relationships that have ended |

### 2. The wiki as a facet

Already in the implementation being ported: wiki sources (llm-wiki, Obsidian,
`docs/`) as unreviewed background, and `wiki build`, which renders the graph
as a browsable, deterministic wiki.

| # | Issue |
|---|---|
| [#24](https://github.com/buchochelliq-labs/teialo/issues/24) | The wiki for agents: an index for LLMs, pages as MCP resources, links from tool answers |
| [#25](https://github.com/buchochelliq-labs/teialo/issues/25) | Eval conditions for the wiki facet |
| [#26](https://github.com/buchochelliq-labs/teialo/issues/26) | LLM-written wiki pages: synthesis across entities, labelled as inferred |
| [#27](https://github.com/buchochelliq-labs/teialo/issues/27) | Wiki sections and page layout driven by packs |
| [#28](https://github.com/buchochelliq-labs/teialo/issues/28) | Wiki follow-ups: "edit this fact" links, changes since the last sync, `lint` |

### 3. Evaluation

| # | Issue |
|---|---|
| [#14](https://github.com/buchochelliq-labs/teialo/issues/14) | Trustworthy evaluation (umbrella) |
| [#30](https://github.com/buchochelliq-labs/teialo/issues/30) | Eval statistics: the remaining runs |
| [#32](https://github.com/buchochelliq-labs/teialo/issues/32) | Fewer tools: confirm parity by eval |
| [#31](https://github.com/buchochelliq-labs/teialo/issues/31) | Index-style digest: comparison run, then an index option for the synced file |
| [#15](https://github.com/buchochelliq-labs/teialo/issues/15) | Cheaper evals |

### 4. Context quality and retrieval

| # | Issue |
|---|---|
| [#16](https://github.com/buchochelliq-labs/teialo/issues/16) | Freshness: link claims to evidence and flag stale facts |
| [#17](https://github.com/buchochelliq-labs/teialo/issues/17) | Retrieval benchmark, contextual indexing and aliases (before hybrid search) |
| [#10](https://github.com/buchochelliq-labs/teialo/issues/10) | Hybrid search (only if #17 shows lexical misses) |
| [#19](https://github.com/buchochelliq-labs/teialo/issues/19) | Rank context by query-seeded Personalized PageRank |

### 5. Agents

| # | Issue |
|---|---|
| [#18](https://github.com/buchochelliq-labs/teialo/issues/18) | Learn from agent sessions: proposals as small deltas |
| [#9](https://github.com/buchochelliq-labs/teialo/issues/9) | Claude Code hook: facts for what the prompt names |
| [#13](https://github.com/buchochelliq-labs/teialo/issues/13) | Agent-friendly CLI: `--json` output |
| [#11](https://github.com/buchochelliq-labs/teialo/issues/11) | Explorer subagent |

### 6. Standards and interchange

| # | Issue |
|---|---|
| [#20](https://github.com/buchochelliq-labs/teialo/issues/20) | Predicate registry mapped to SKOS and PROV-O, and a JSON-LD export |
| [#12](https://github.com/buchochelliq-labs/teialo/issues/12) | Read-only SPARQL via Oxigraph |

### Later-version options

| # | Issue |
|---|---|
| [#21](https://github.com/buchochelliq-labs/teialo/issues/21) | OWL export and reasoning |
| [#23](https://github.com/buchochelliq-labs/teialo/issues/23) | SHACL shapes to validate packs and proposals |
| [#22](https://github.com/buchochelliq-labs/teialo/issues/22) | Full GraphRAG over unstructured sources |

### Long-term vision

An aspiration, well beyond the options above. Teialo stays complete as a
single local instance, with no network or server; distribution would be an
optional layer on top.

| # | Issue |
|---|---|
| [#48](https://github.com/buchochelliq-labs/teialo/issues/48) | Teialo as a distributed knowledge graph: instances share signed, traceable facts, and each decides whom it trusts |

Data-specific work stays in open-data-suite-ontology's own backlog: verified
SQL queries, semantic layers, ODCS contracts, OpenLineage, dbt benchmarks and
the Microsoft IQ sources. When OpenDataSuite adopts Teialo, these become
source plugins built on it.
