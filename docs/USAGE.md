# open-data-suite-ontology

A layered, provenance-preserving ontology that agents use to understand what
to build. It merges a **central** ontology (shared vocabulary and concepts,
consumed from git today and from a hosted service later) with **repository**
facts and a **local** overlay. Then it serves the result to agents over MCP,
with every value traceable to its source and every disagreement kept visible.

It complements [OpenDataSuite](https://github.com/buchochelliq-labs/open-data-suite):
ODS understands the dbt project (assets, keys with evidence, lineage, impact);
the ontology adds meaning, agreed facts and a review path, using the same ids.
See [docs/ECOSYSTEM.md](docs/ECOSYSTEM.md). It started as a Rust port of the
context layer in [`dbt-skills`](https://github.com/buchochelliq-labs/dbt-skills);
see [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and
[docs/MIGRATION.md](docs/MIGRATION.md).

## Quick start

```sh
cargo install teialo                        # installs `teialo`
cd your-repo
teialo init --central https://github.com/buchochelliq-labs/teialo
echo .teialo/ >> .gitignore
teialo sync                                     # fetches sources, writes teialo.lock
teialo search customer
teialo show concept:customer                    # resolved values, provenance, conflicts
```

Connect your coding agents in one step:

```sh
teialo init --agents claude-code,copilot,generic   # also works after teialo init
```

- **Claude Code:** `.mcp.json` with the `teialo` server, the `ontology-grounding`, `derive-facts` and `steno` skills in `.claude/skills/`, and
  `CLAUDE.md` importing your digest.
- **Copilot:** `.vscode/mcp.json`, the agent in `.github/agents/`, the skills
  in `.github/skills/`, and a pointer in `.github/copilot-instructions.md`.
- **Generic:** a section in `AGENTS.md` naming the MCP servers and the CLI
  fallback.

Commit those files. Re-running is safe: MCP configs are merged and teialo's
Markdown sections are replaced. `--extension <file>` adds another tool's MCP server,
skill and instructions; see [PLUGINS.md](PLUGINS.md#agent-setup).

For Claude Code there is also a plugin with the same server, skills and
agent (it needs `teialo` on PATH):

```
/plugin marketplace add buchochelliq-labs/teialo
/plugin install teialo@teialo
```

Prebuilt `teialo` binaries for Linux, macOS and Windows are attached to each
[release](https://github.com/buchochelliq-labs/teialo/releases), and
the crates are on crates.io (`teialo` and its libraries `teialo-core`, `teialo-store`,
`teialo-workspace`, `teialo-mcp`). A program can use `teialo` as a library, without
the command: see [EMBEDDING.md](EMBEDDING.md). From a checkout, `cargo install --path
crates/teialo-cli` installs `teialo` too.
Releases follow the buchochelliq-labs standard,
[rab, the Release Asset Bundle](https://github.com/buchochelliq-labs/release-asset-bundle):
`rab.yml` says what is published and built, and
`python3 .github/rab/scripts/release.py tag` on `main` starts the release.

Agents can read (`ontology_status`, `ontology_overview`, `ontology_search`,
`ontology_entity`, `ontology_context`, `ontology_evidence`) and propose (`ontology_propose`).
`ontology_overview` shows what the graph contains (types, predicates, main
concepts, standards, sources) for when a search finds nothing.
`ontology_context` returns several entities and their relationships in one call,
and, when the entities named are not directly related, the shortest chain
between them under `paths`: each step cited, with dbt keys and columns labelled
as structure, not lineage. `response_format: concise` (on `ontology_context` and
`ontology_entity`) leaves out qualifiers and types, cites one source per fact
and shortens the neighbours' text; conflicts stay whole. On the SaaS pilot it
saves about an eighth of the characters. `ontology_path` is deprecated and will be
removed in the next release; `ontology_neighbors` is gone (use
`ontology_context` with `depth`).
They cannot sync, accept or write files. Agents only learn from tools they
think to call, so they also get a digest of the team's agreed facts to read up
front: `teialo init` sets `[context] path = ".teialo/context.md"` in `teialo.toml`,
and every `teialo sync` rewrites it (`teialo context --out <file>` writes one by
hand).

The digest is generated per person from their synced store (like the store,
don't commit it unless your team chooses to), stays within a size budget
(`--max-chars`), and cites each fact's source and authority.
`teialo context --style index` writes a smaller map instead, of about 2 KB:
- each key entity on one line with its id;
- the rules, open known issues and unresolved conflicts;
- pointers to `ontology_entity` and `ontology_context` for the detail.

`--expand-for "<question>"` adds, in full, the entities the question names.

A person reviews proposals:

```sh
teialo proposals review            # read, accept and reject them on one screen
teialo proposals list
teialo proposals accept <digest>   # appends to .ontology/accepted.yaml; you commit it
teialo proposals reject <digest>
```

`--value "<text>"` accepts a corrected value. In `review`, `e` corrects one in
your editor, `s` skips it, and `A` accepts together every one you have had on the
screen and not skipped.

On a terminal the commands draw tables, trees and colour with
[rs-rich](https://github.com/buchochelliq-labs/rs-rich-cli), and `review` is a
full-screen app on its intuiTUIve framework. Output that is piped or redirected
stays plain text without styling, and `show` and `neighbors` print JSON there
(`--json` prints it on a terminal too). `NO_COLOR` turns colour off. Control
characters in a fact or a proposal are shown as `�`, never sent to the terminal.

In CI, `teialo sync --locked` uses the commits pinned in `teialo.lock`.

For a dbt project, add OpenDataSuite as a source (`pip install opendatasuite`)
through the script in [`examples/opendatasuite`](../examples/opendatasuite), which
also has the agent extension that runs `ods mcp` next to `teialo mcp`:

```toml
[[source]]
id = "dbt"
layer = "repository"
kind = "command"
command = ["python3", "tools/ods_source.py"]
role = "structure"
```

A markdown wiki (an [llm-wiki](https://github.com/nvk/llm-wiki) topic, an
Obsidian vault, or `docs/`) can be a source too. Each article becomes a
`Document` entity about the concepts and models its `[[links]]` and tags name.
Agents see articles as unreviewed background, kept apart from the team's
agreed facts. A team fact always comes first, and an article's statement
becomes a fact only through a proposal a person accepts. Articles are not in
the digest.

```toml
[[source]]
id = "research"
layer = "local"                          # or repository/central for a team wiki in git
kind = "wiki"
path = "~/wiki/topics/subscription-metrics"
# authority = "declared"                 # for hand-written pages; LLM-compiled ones stay "inferred"
```

The other way round, `teialo wiki build docs/ontology` writes the ontology as a
browsable wiki: one page per entity, in the sections the packs give (with the
data-modelling pack: concepts, models, standards and known issues). Each
page groups facts into agreed, observed and inferred, then lists unresolved
conflicts, open known issues, relationships and wiki background. A type that
no pack gives a section has its own, named after the type. Every fact
cites its source, authority and file. The pages use plain relative links, so
the folder opens as an Obsidian vault and renders on GitHub. The output
depends only on the synced store and your team's layouts, so you can commit it and review it in a PR,
and `teialo wiki build docs/ontology --check` fails in CI when the folder is out
of date. Every page is marked as generated: a later build replaces or removes
only its own pages, and a `wiki` source never reads them back. To change a
fact, edit the source it cites.

Where your team has [arranged the page](#the-app) of a type, the wiki follows
it: your sections, in your order, as tables, blocks or lists, with or without
sources and authority. Disagreements are always listed, whatever the layout,
and a page says how many facts its layout leaves out.

## Taking your facts out

To take everything, name a new folder:

```sh
teialo export --all --out my-export
```

This first lists each file, what it holds and what it cannot say, and then
asks. It works offline and needs no account. You get:

| File | What it holds |
|---|---|
| `README.md` | What is in each file, what is in none, and how to read them |
| `graph.jsonld` | Every fact as its source gave it, one graph per source |
| `workspace.json` | What is not a fact and changes an answer: which source wins, your choices of meaning, page layouts, proposals, the code that facts were read from, and what teams said of each other's facts |
| `glossary.ttl`, `catalog.ttl`, `links.sssom.tsv`, `contract.odcs.yaml` | The part that fits each open standard, for other tools. Only if there is something to put in it |

Facts that `onto:scope` limits are named and left out. `--include-restricted` takes them
too, in `graph.jsonld` only. The addresses, paths and commands your sources are read with are not taken, as
they can hold what only your team should see: keep your `teialo.toml` and your pack too.

To put it back, name a folder that has no workspace:

```sh
teialo --root new-workspace restore my-export
```

The restored workspace gives the same answers. Your team's own pack is in
`.ontology`, to edit as before, in new files. The other sources say what they said when
they were exported, and `teialo status` shows that date. To read one again, give
it the kind and settings it had in `teialo.toml`. The copy they read is in
`.teialo/`, on this machine only.

[examples/read-export](../examples/read-export/read_export.py) reads an export in Python, without Teialo.

For one file at a time:

```sh
teialo export --out ontology.jsonld                # everything you have synced
teialo export --out concepts.jsonld --source repo  # one source
teialo export --format skos --out glossary.ttl     # your glossary, for other glossary tools
teialo export --format dcat --out catalog.ttl      # your data catalogs, for data portals and catalog tools
teialo export --format odcs --about Sales --out sales.odcs.yaml   # a start on a data contract
```

This writes [JSON-LD](https://www.w3.org/TR/json-ld11/), which RDF tools read
without knowing Teialo. Each source is a graph of its own. Names, definitions and links use
SKOS, PROV-O and the other standard terms your packs map to, and every fact
keeps its source, authority, dates and qualifiers.
[VOCABULARY.md](VOCABULARY.md) specifies the format, how to map your own types and
predicates (`maps_to`), and what is not included.

Before you share a file:

- It holds facts you synced with your own access, and reviewers' names. Limit it with
  `--source` if not everyone may see them. Facts that `onto:scope` limits
  are always left out, and the command says how many.
- Give your names an address, so that they can't be confused with another team's:

```toml
[export]
base = "https://data.example.com/ontology/"
```

## Sharing facts between teams

Teams in one organisation can use each other's facts. There is no server: a team
publishes a file to a folder the teams already share (a repository, a drive, a
synced bucket), and another team borrows it. Say who you are and where that folder is, in
`teialo.toml`:

```toml
[team]
name = "Analytics"          # shown with every fact you share
shared = "../shared-facts"  # the folder; each team gets its own inside it
```

**Publish** one source at a time, by name:

```sh
teialo publish repo              # shows what the other teams would get, then asks
teialo publish repo --dry-run    # only shows it
```

- Copies cannot be recalled. Look at the list before you say yes.
- Facts that `onto:scope` limits are left out, with everything about a limited
  thing and every link to it. The command tells you how many; the file does not
  say that anything is missing. Text is not searched: a definition that names a
  limited thing needs a scope of its own.
- The file has your team's name, not the names of the people who reviewed the facts,
  nor their reasons. It does say in which of your files each fact is.
- A source synced with a person's own access (a catalog, a command, a wiki, a
  pack from a git address) is refused, as the others may not be allowed to see it. If they
  may, pass `--own-access`.
- A borrowed source cannot be published again. Only the team it is from does that.
- Publishing again makes the next version, or nothing if nothing changed.

**Borrow** what another team published:

```sh
teialo borrow                    # what is in the shared folder
teialo borrow analytics/repo     # shows what it would bring, then asks
```

This adds a source to `teialo.toml`, for you to commit:

```toml
[[source]]
id = "analytics/repo"            # the team and its source; only a borrowed source has a `/`
layer = "central"
kind = "borrowed"
path = "../shared-facts/analytics/repo.jsonl"
# adopt = ["grain"]              # types and predicates whose set-up counts here too
```

- **The same id is the same thing.** If you both describe `concept:customer`, their
  facts are added to yours. The command lists such things first, and where you would
  disagree. A disagreement is shown like any other, and your source priority can settle it.
- **You see whose fact it is.** A fact they reviewed says `analytics/repo reviewed by
  Analytics`. In the wiki it is under *From other teams*, not *Agreed*. The digest,
  which has your team's facts, leaves it out. The source's version has the date the facts are of.
- **It cannot change how your own facts are read.** What their file says of types and
  predicates (cardinality, behaviour, summaries, mappings) is not used until you list the id in
  `adopt`. Their team-wide rules are not added to your answers, their
  default meanings do not count, and they cannot limit who reads your facts.
- **A bad file changes nothing.** `teialo sync` checks the file and replaces the whole set.
  If it is missing, damaged, older than the version you have or does not follow from it, you keep
  the facts you had, and the sync says why.

The check finds damage. It does not prove who wrote the file: anyone who can write to
the shared folder can. Let only the right people write there, for example with a
repository whose changes are reviewed.

## Saying what you make of another team's facts

A team can check, challenge and rate the facts it borrows, and the team they are
from sees it. It all goes back as one more file in the shared folder, `feedback.json`,
which only your team writes. The other teams have it after their next `teialo sync`.

```sh
teialo feedback check Customer definition        # your team looked, and it holds
teialo feedback challenge Customer definition "Refunds no longer count" --out-of-date
teialo feedback rate Customer definition --helped        # or --did-not-help
teialo feedback withdraw Customer definition     # take back a check or a challenge
teialo feedback                                  # what has been said of what you borrowed
```

- **A check is of one exact fact.** If the fact changes, it has not been checked. No team can
  check or challenge its own.
- **A challenge shows wherever the fact does**, in every team that has it, agents' answers
  included, with your reason. The team it is from corrects the fact and publishes again, or keeps it
  (`teialo feedback keep Customer definition "why"`), and then both reasons show.
  Your reason is one line that everyone can read: leave out people's names.

**What was used.** To count which borrowed facts agents are given, and to let them say
whether those helped:

```toml
[team]
name = "Finance"
shared = "../shared-facts"
usage = true            # count the borrowed facts in agents' answers
agent_ratings = true    # give agents a tool, ontology_rate, to say what helped
```

Both are off unless you turn them on. Counts and ratings stay on each machine, in `.teialo/`, until
someone there shares them:

```sh
teialo feedback send    # shows what waits, then asks
```

- The file has the fact, your team's name and totals by day. It never has a question, an answer or a
  person.
- What is counted is each fact in an answer of `ontology_entity` or `ontology_context`,
  once an answer. *Given to an agent* does not mean that it was used. Search results, paths and
  the digest are not counted.
- Counting never holds up an answer. If it fails, the answer is given all the same.
- `agent_ratings` adds a tool to every request of your agents, about 900 characters.
- People of one team can share at the same time in a folder that they all open directly: each waits
  for the other, using an empty `.feedback.lock` beside the file. In a repository or a synced
  copy, nothing can hold the others back: pull before you send, as you would for any file. The lock need not be committed.

**What became of yours:**

```sh
teialo impact    # which of your facts other teams use, how they rate them, what they challenge
```

Ratings from agents and from people are shown apart. *Helped* does not mean *correct*: no
rating or count checks a fact, changes how sure it is, or moves it in an answer.
`teialo app` has all of this on its **Teams** page and beside each fact.

## Adding facts

```sh
teialo add "Refund policy" "Applies to" "Orders under 30 days old" --kind Policy
teialo add --file facts.csv            # many at once
teialo add --file facts.csv --dry-run  # only show what would change
```

A fact is a thing, what it says, and a value. The command shows what each row
would make, what it links to and what it disagrees with, then asks. Where nobody can
answer, as in a script, it writes only with `--yes`. If one row is wrong,
its line is named and none are added. Facts go to `added.yaml` in your own pack
with your name (`--by`, or git's `user.name`); you commit that file. Agents do not
use this: they propose, and you review.

A file has one fact a row: thing, what it says, value and, if you like, the kind of
thing. It can be CSV, tab-separated, or written by hand as `thing | says | value`.
A first row of `thing,says,value,kind` is taken as a heading. Where the first row
could be read in more than one way, the command stops and asks for `--format`
(`csv`, `tsv` or `pipe`). `--file -` reads
standard input.

## A business glossary and a data catalog

`packs/catalog-glossary` is a ready-made vocabulary for both. Adopt it alone, or
beside the data-modelling pack:

```sh
teialo init --central https://github.com/buchochelliq-labs/teialo \
  --central-path packs/data-modelling --central-path packs/catalog-glossary
```

In a repository that has `teialo.toml`, add a `[[source]]` with that `path`
instead. The pack holds no terms or tables: write your own, with `teialo add`, in
the app, or as YAML in your own pack
([an example](../fixtures/catalog/.ontology/glossary.yaml)).

```sh
teialo add "Sales glossary" "owner" "Finance" --kind glossary
teialo add "Revenue" "means" "Money earned from paid orders." --kind term
teialo add "Net revenue" "broader term" "Revenue" --kind term
teialo add "Net revenue" "in glossary" "Sales glossary"
teialo add "Company data" "owner" "Data team" --kind catalog
teialo add "Sales" "owner" "Data team" --kind dataset
teialo add "Sales" "in catalog" "Company data"
teialo add "orders" "in dataset" "Sales" --kind table
teialo add "table:orders#net" "stands for" "Net revenue" --kind column
```

| Kind | What you can say of it |
|---|---|
| Glossary | `owner` |
| Term | `means`, `also called`, `broader term`, `related term`, `in glossary`, `owner`, `term status` (draft, approved or deprecated), `replaced by` |
| Catalog | `in catalog`, `publisher`, `owner` |
| Dataset | `in catalog`, `theme`, `keyword`, `available at`, `publisher`, `owner` |
| Table | `in dataset`, `has column`, `relation` (the name to query it by), `asset kind`, `stands for`, `theme`, `keyword`, `available at`, `owner` |
| Column | `data type`, `stands for` |

- **Add your own fields.** Any other words work too: `teialo add "Revenue" "reported
  in" "GBP"` makes a new one.
- **Narrower terms** need no entry: say `broader term` on the narrower one, and the
  broader one's answer shows it.
- **With the data-modelling pack**, a term is its business concept and a table its data
  asset, so there is one list of each.
- **A term that teams count differently** works as below, with nothing more to set up.
- `teialo export` writes them as SKOS and DCAT, and tables as a draft data contract: see [VOCABULARY.md](VOCABULARY.md).

### Glossaries from other tools, and back

[SKOS](https://www.w3.org/TR/skos-reference/) is the W3C standard for glossaries. To
read one, export it from the other tool as Turtle (`.ttl`, `.nt`) or JSON-LD
(`.jsonld`, `.json`), and add it to `teialo.toml`:

```toml
[[source]]
id = "finance"
layer = "central"
kind = "skos"
path = "glossaries/finance.ttl"
# language = "en"                          # which one to read, if there are several
# map = { "skos:Concept" = "BusinessConcept" }   # if your packs have several words for one
```

`teialo sync` then reads its terms in your packs' words: a `skos:broader` is your
"broader term". The catalog-glossary pack has a word for all the common ones.

- **A term keeps its address as its id.** Another team's Revenue is never taken for
  yours because the names are alike.
- **Nothing is dropped unsaid.** What your packs have no word for keeps its own address
  as its name. Sync lists that, and what it left out, such as other languages:
  Teialo holds one for now.
- **Nothing in the file is fetched**, and a damaged file keeps the last good facts.

`teialo export --format skos` writes your terms and glossaries as Turtle, as they are
answered now. SKOS has no place for some of what Teialo knows, so the command
says what those are: who said a fact and how sure they are, disagreements, dates and
proposals. Your own fields, such as the owner, are written in your own words,
which other tools may pass over. The JSON-LD export keeps everything.

Set `base` under `[export]` first, ending in `/`: some tools ignore what
follows a `#` in an address, and would take all your terms for one. With the
same base, a glossary you edit in another tool comes back under your own ids.

### Data catalogs from other tools, and back

[DCAT 3](https://www.w3.org/TR/vocab-dcat-3/) is the W3C standard for data catalogs.
Data portals publish it and many catalog tools export it, as Turtle or JSON-LD:

```toml
[[source]]
id = "city"
layer = "central"
kind = "dcat"
path = "catalogs/city.ttl"
```

It takes the same settings as a `skos` source, and keeps to the same rules: addresses
stay as ids, nothing is fetched, and nothing is dropped unsaid. With the
catalog-glossary pack:

- **Catalogs, datasets, publishers, themes and keywords** become yours to ask about. A
  catalog inside another catalog stays one.
- **`available at`** is the address on each of DCAT's distributions. Its format, size
  and title come along as details of it.
- **Themes join catalogs and glossaries.** A theme's address is the term's id, so with
  that glossary as a `skos` source the dataset leads to its definition.
- **Two catalogs that describe one dataset** stay two sources. Where they disagree, you
  see a conflict, with who says what.

`teialo export --format dcat` writes one catalog that lists the others: your own, and
each one you read as a catalog of its own inside, not mixed with yours. A record for each
entry says which source described it and when that was read. The command says what DCAT
has no way to say. Above all, DCAT describes datasets, not what is in them: columns and
keys are left out, and only the JSON-LD export has them.

Some portals ask for more than DCAT does. Those of the EU (DCAT-AP) want a title, a
description and a publisher for every catalog: give yours with `teialo add`. The licence
of a dataset or a theme from the EU's own list is not something Teialo adds for you.

### Data contracts, read and started

[ODCS](https://bitol-io.github.io/open-data-contract-standard/latest/), the Open Data
Contract Standard, is an open format for what a team promises about its tables. Add a
contract, or a folder with contracts anywhere inside it (`*.odcs.yaml`):

```toml
[[source]]
id = "contracts"
layer = "repository"
kind = "odcs"
path = "contracts"
```

You need the catalog-glossary or the data-modelling pack. You can then ask about the
tables, columns, types, keys, relationships and owners in them.

- **A contract says what should be true.** Its facts are `declared`: nobody tested them,
  and Teialo runs no quality checks.
- **A contract that disagrees with dbt or your catalog is a conflict**, with who says
  what. The same type in other words (`VARCHAR` and `character varying(36)`) is not.
- **A table is the one you already have** if its full name in the database is the same,
  from its `physicalName` and the contract's server. If the names don't match, sync says
  so: give the table the custom property `teialoId`, with its id here, in the contract.
- **A column leads to its glossary term** where the contract links to one with the type
  `businessDefinition`, and the address is exactly that of a term you have. Others are
  listed, never guessed.
- **Drafts are not facts.** A contract whose status is `draft`, `proposed` or `retired` is left out.
- **Version 3 only.** Any other version is refused, and what the file said before stays.

`teialo export --format odcs` writes a start on a contract from what you know. Choose
tables with `--about`: a table, or a dataset for all of its tables. It is a draft and says
so. A person still adds what Teialo can't know, such as where the data is and
what quality you promise, and the command lists what is missing.

### Linking terms of different glossaries

Finance and sales can each have a Revenue. Teialo merges nothing: each keeps its own
definition and source, and a link says how one stands to the other. Ask about one,
and the answer shows the linked one too, with where it came from and who linked them.

```sh
teialo links suggest                       # terms of different glossaries that share a name
teialo proposals review                    # both side by side; you decide
teialo links                               # every link, the broken ones first
teialo export --format sssom --out links.sssom.tsv
```

| Link | Say it when |
|---|---|
| `same as` | they mean exactly the same. This carries over: if A is the same as B, and B as C, then A is the same as C |
| `close to` | they are alike, and not the same |
| `broader elsewhere`, `narrower elsewhere` | the other one is broader, or narrower |
| `related elsewhere` | they are related in some other way |

- **A person confirms each link.** A shared name is a reason to look, never a link. Teialo
  suggests, an agent may propose, and nothing counts until you accept it. You can accept
  it as another kind (`--as close`). One you reject does not come back.
- **You see the whole chain first.** Where `same as` would join more than two terms, all of them
  are shown before you confirm.
- **Terms you count differently are not the same.** Use
  [meanings](#words-teams-count-differently) for those; the review warns you.
- **A link does not vanish.** If the source of a term is removed, its links are marked
  broken. If a link was only in the source you removed, sync says so.

`teialo app` has the same on its **Review** and **Links** pages. The link kinds come from the
catalog-glossary pack; [any pack can name its own](ARCHITECTURE.md#links-between-glossaries).

[SSSOM](https://mapping-commons.github.io/sssom/) is an open standard for sharing such links,
with who made each and why. Teialo writes version 1.0. Set the licence your links are
under, as the standard asks for one:

```toml
[export]
base = "https://data.example.com/ontology/"
license = "https://creativecommons.org/licenses/by/4.0/"
```

To read links that others made, add their file:

```toml
[[source]]
id = "group-links"
layer = "central"
kind = "sssom"
path = "glossaries/links.sssom.tsv"
# metadata = "glossaries/links.sssom.yml"   # if it is in a file of its own
```

A link that a tool made and nobody reviewed is shown as not confirmed, and does not
carry over. Sync says what it could not keep.

## Words teams count differently

If finance counts buyers as customers and support counts account holders, record
both. Each meaning is a thing of its own, linked to the word:

```sh
teialo add concept:buyer "meaning of" concept:customer
teialo meanings                                       # each word and what it can mean
teialo meanings use concept:customer concept:buyer    # what it means to your team
teialo meanings reset concept:customer                # back to the shared default
```

Your team's choice goes to `meanings.yaml` in your own pack; commit it. A team that
has not chosen gets the default that the shared pack sets with
`default_meaning`. With neither, agents ask which one you mean. Say what a table or
measure counts with `counts`, and agents are warned before they mix two
meanings in one answer.

## Facts read from code

Much of what a team relies on is only in its code: that cancelled orders do not
count, what an active customer is. The skill `derive-facts` has your own agent
read the SQL, dbt models and Unity Catalog definitions you name, and suggest such
facts. Ask it, for example: “Derive facts from `models/marts`.” Teialo itself
calls no model.

- **Each suggestion shows its code.** The agent names the file and lines, and says
  whether the code states the fact or it was worked out. Teialo refuses lines that
  do not exist. When you review, the code is shown beside the fact.
- **Nothing counts until you accept it.** You accept, correct, reject or skip each.
  An accepted fact goes to `accepted.yaml` with your name, the file, the lines,
  the commit and a fingerprint of the text, never the code itself.
- **Reading again is quiet.** The same fact from the same code is not suggested
  twice, also not after you rejected it. Rejections are kept on your machine
  (`.teialo/`), so a colleague's agent may suggest the same.
- **Changed code is noticed.** `teialo check` lists the accepted facts whose lines
  changed, and exits with 1, so CI can run it (`teialo sync` first). Code that only
  moved is found. If a fact still holds, `teialo check --confirm <id>` records
  that, with `--lines 12-18` if it is on other lines now. The app's Review page
  shows the same under “Look at these again”.
- **Secrets stay out.** A fact that holds what looks like a password, token or key,
  or a value the cited file gives to such a name, is refused, and so is one that
  repeats an instruction to an assistant. This catches common forms, not all.

Views and metric views that exist only in Unity Catalog are read from a local
copy made with your own access: see
[examples/unity-catalog](../examples/unity-catalog/README.md).

## The app

```sh
teialo app            # prints an address to open in your browser
teialo app --open     # opens it for you
```

In the app a person can look things up, add facts, review what agents
proposed, sync the sources, and arrange their team's pages.

**Add facts.** A fact is a thing, what it says, and a value, such as
`Refund policy | Applies to | Orders under 30 days old`. Type them, or paste
many at once from a spreadsheet. A kind of thing or a kind of fact that the
packs do not have is made when the facts are saved. Before you save, each row
shows what it would make, what it links to and what it disagrees with; if one
row is wrong, none are saved. Facts go to `added.yaml` in your own pack, with
your name. You commit that file.

**Arrange a page.** Each kind of thing has a page. A team chooses its sections,
the facts in each, whether they show as a table, cards or a short list, and
whether to show who says so and how sure it is. This is kept in `layouts.yaml`
in your own pack:

```yaml
layouts:
  - type: Dashboard
    sections:
      - { title: Read this first, show: [known_problem], as: cards }
      - { title: Facts, show: ["*"] }   # "*" is everything no other section shows
```

A layout changes no fact and nothing an agent is told. When it leaves facts
out, the page says how many.

**Say what a word means.** A word with several meanings lists them on its page,
with what counts each. *Use this one* chooses for your team.

**Share with other teams.** *Teams* lists what the other teams have published and
what you can share. *Look* and *Share* show what would happen before anything does. See
[Sharing facts between teams](#sharing-facts-between-teams).

**Who can reach it.** The app listens on this machine only, and answers only
requests with the key in the address it printed. The key is new each time.
`--open` passes the address to your browser as a command, which other people
logged in to the same machine may be able to see; without it, the address is only printed.

## Layout

| Path | What |
|---|---|
| `crates/teialo-core` | Claims, provenance, authority, layers, the `Source` trait, conflict resolution |
| `crates/teialo-store` | The `Store` interface (generations per source, search, bounded traversal, proposals), its in-memory and SQLite backends, and the conformance suite for backends |
| `crates/teialo-workspace` | `teialo.toml`, pack format, git/pack/wiki/command sources, `teialo.lock`, sync, proposal review, and `Graph`: every question the command and the MCP server answer |
| `crates/teialo-mcp` | MCP server (`rmcp`, stdio): each tool is a `Graph` method |
| `crates/teialo-cli` | The `teialo` binary, and the `teialo` library for a program that has Teialo inside it ([EMBEDDING.md](EMBEDDING.md)) |
| `crates/teialo-testkit` | The test kit. Without features: a graph in a few lines for another project's tests, with snapshots ([its README](../crates/teialo-testkit/README.md)). With `sessions` and `llm`: fixture workspaces, scripted scenarios, replay, model-driven episodes |
| `crates/teialo-py` | The Python package `teialo`: the graph inside a Python program ([its README](../crates/teialo-py/README.md)) |
| `examples/opendatasuite` | OpenDataSuite as an external source: dbt assets, columns, keys and relationships with ODS's evidence |
| `packs/data-modelling` | The central pack: the data-modelling vocabulary, what its types are for (sections, standards with every answer, known issues), and example concepts |
| `packs/catalog-glossary` | The vocabulary for a team's own business glossary and data catalog, with no terms or datasets of its own |
| `packs/software-architecture` | An example pack for another domain, with no data-modelling types |
| `skills/`, `agents/`, `.github/agents/` | Agent skills and the agent definition (Claude Code and Copilot formats), tested against the live tool list |
| `scenarios/` | Scripted agent/human scenarios run on every PR |
| `fixtures/` | Fixture workspaces. `architecture` and `catalog` have no dbt project or other tool |
| `examples/fixture-api` | Another project's tests, with the test kit as their only dependency |

## Tests

```sh
cargo test --workspace --all-features
# Fixtures keep their records in memory; to run on SQLite instead:
TEIALO_TEST_STORE=sqlite cargo test --workspace --all-features
```

To write a test's snapshots again after a change you meant (the files under
`tests/golden/`, and any written with `assert_snapshot!`), run it with
`TEIALO_SNAPSHOT=write` and read the difference before committing it.

Three tiers share one session and transcript format:

1. **Scripted scenarios** (`scenarios/*.yaml`): agent and human steps against
   the real MCP server, with expectations and invariants, on every PR.
2. **Small local model** (`.github/workflows/agent-eval.yml`): llama.cpp
   serves a ~1.5B GGUF model on the CI runner; the model plays the agent and a
   script plays the person. Hard assertions are safety invariants. To run it
   locally, point `TEIALO_LLM_BASE_URL` at any OpenAI-compatible endpoint and run
   `cargo test -p teialo-testkit --features llm --test llm_episode -- --nocapture`.
3. **Record and replay**: transcripts from model runs are JSON lines that
   replay deterministically as regression tests.

Separately, [`evals/`](evals/README.md) measures whether the ontology helps: the
same modelling tasks run with OpenDataSuite's tools only, the ontology's only,
and both, scored by checks and a judge model (`teialo-eval`, or the manual
`Evaluate` workflow, which has free provider presets).

## Status

First slice. See [docs/MIGRATION.md](docs/MIGRATION.md) for what has been ported
from dbt-skills and what has not.

## License

Apache License 2.0: see [LICENSE](LICENSE). OpenDataSuite is also Apache-2.0.
