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

## Design goals

- **Lightweight.** Runs in-process with an in-memory store, so it works as a
  fixture in unit and integration tests as well as in production.
- **Open backends.** Storage sits behind one interface. Every backend passes
  the same conformance suite.
- **Pluggable sources.** Knowledge comes in through source plugins (packs,
  git, markdown wikis, commands, and domain plugins such as dbt via
  OpenDataSuite) that emit claims with provenance.
- **Domain-neutral core.** Domain vocabulary, such as data modelling, comes
  from packs, not from the core.
- **Wiki as a facet.** The wiki is generated from the graph and is a
  first-class way for people and LLMs to read it.

## Status

Teialo is being extracted from
[open-data-suite-ontology](https://github.com/buchochelliq-labs/open-data-suite-ontology),
where the core was built and evaluated with dbt projects. That repository
becomes the OpenDataSuite integration built on Teialo. The plan and the
migrated backlog are in this repository's issues.
