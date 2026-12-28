# The export's vocabulary

`teialo export` writes [JSON-LD 1.1](https://www.w3.org/TR/json-ld11/), a W3C
standard that any RDF tool can read. This page specifies what is in it, so that
you can use an export without Teialo.

## One graph per source

The file is a list of **named graphs**, one for each source, so who said what is
never lost when files are merged. The graph's own node gives the source's kind,
layer and version, and when it was last read (`prov:generatedAtTime`). In it,
each fact is said in two ways:

1. **Plainly**, on the entity's node: what holds now, in the terms of a
   standard where there is one. Proposals and facts that have ended or not begun are
   not here. Two sources that disagree each say so in their own graph.
2. **As an `rdf:Statement`**, with nothing left out: every fact as its source
   gave it, whatever its dates, with the properties under
   [Statements](#statements).

Use the first to look things up with standard tools, and the second for anything
that depends on trust, dates or qualifiers.

## Standard terms

| In Teialo | In the export |
|---|---|
| `onto:label`, `onto:alias`, `onto:hidden_alias`, `onto:definition` | `skos:prefLabel`, `skos:altLabel`, `skos:hiddenLabel`, `skos:definition` |
| `onto:type` | `rdf:type`, with the team's type and the standard term it maps to |
| `onto:subtype_of` | `rdfs:subClassOf` |
| the types `onto:Type` and `onto:Predicate` | `rdfs:Class` and `rdf:Property`, beside Teialo's own |
| who recorded a fact, what it was derived from | `prov:wasAttributedTo`, `prov:wasDerivedFrom` |

A pack says the same for its own types and predicates with `maps_to`:

```yaml
types:
  - id: BusinessConcept
    maps_to: skos:Concept
predicates:
  - id: refines
    maps_to: skos:broader
```

`concept:invoice refines concept:document` is then exported as
`skos:broader`, and the mapping itself as `rdfs:subPropertyOf` (for a type,
`rdfs:subClassOf`). So map only to a term that is true of every use: each
`refines` is a `skos:broader`. The value is a term with one of the prefixes
`dcat`, `dcterms`, `foaf`, `org`, `prov`, `rdfs`, `schema`, `skos` or `vcard`, or a whole
`https://` address. A predicate whose `range` is `literal` uses its term for texts
and numbers only, and any other for links only. What no pack maps keeps the
team's own name.

The packs in this repository map:

| Pack | Mapped to |
|---|---|
| data-modelling | `BusinessConcept` → `skos:Concept`, `DataAsset` → `dcat:Dataset`, `refines` → `skos:broader`, `relates_to` → `skos:related`, `derived_from` → `prov:wasDerivedFrom` |
| catalog-glossary | As data-modelling, and `Glossary` → `skos:ConceptScheme`, `in_glossary` → `skos:inScheme`, `Catalog` → `dcat:Catalog`, `Dataset` → `dcat:Dataset`, `theme` → `dcat:theme`, `keyword` → `dcat:keyword`, `publisher` → `dcterms:publisher`, `available_at` → `dcat:distribution`, `in_catalog` → `dcat:inCatalog`, `in_dataset` → `dcterms:isPartOf`, `replaced_by` → `dcterms:isReplacedBy`, `top_term_of` → `skos:topConceptOf`, `scope_note` → `skos:scopeNote`, `example` → `skos:example`, `code` → `skos:notation`, `same_as` → `skos:exactMatch`, `close_to` → `skos:closeMatch`, `broader_elsewhere`, `narrower_elsewhere` and `related_elsewhere` → `skos:broadMatch`, `skos:narrowMatch` and `skos:relatedMatch` |
| software-architecture | `Term` → `skos:Concept`, `depends_on` → `dcterms:requires`, `supersedes` → `dcterms:replaces` |

### A text where the standard has a thing

Some standard properties lead to a thing of its own where a team has one text: the
address of the data, or the name of a team. A predicate that maps to one of these can
have that text as its value, and exports write the thing around it:

| Maps to | The text goes to | On a new |
|---|---|---|
| `dcat:distribution` | `dcat:accessURL` | `dcat:Distribution` |
| `dcterms:publisher`, `dcterms:creator`, `dcterms:contributor` | `foaf:name` | `foaf:Agent` |
| `dcat:contactPoint` | `vcard:fn` | `vcard:Kind` |

In SKOS and DCAT exports, the fact's qualifiers with a standard's name, such as
`dcat:mediaType`, go on it too. The qualifier `id` is its address and `type` its class,
if it came in with them. A predicate whose `range` is `literal` is then not a kind of the
standard's property, so the mapping itself is only in the statements.

## Names

An entity, type or predicate is named by the **base** followed by its id. Set
the base in `teialo.toml` to an address your team controls:

```toml
[export]
base = "https://data.example.com/ontology/"
```

`concept:order` is then `https://data.example.com/ontology/concept:order`.
Without a base it is `urn:x-teialo:concept:order`, which names nothing outside
your workspace: two teams' exports would seem to talk about the same things.

- Every byte of the id's UTF-8 that is not a letter, a digit or one of `-._~:` is
  written as `%` and two capital hexadecimal digits. Decoding gives the id back.
- An id that is itself an `http://` or `https://` address or a URN is used as it is,
  unless it is under the base.
- `onto:` ids are this page's terms, under `https://teialo.buchochelliq-labs.com/ns#`:
  `onto:scope` is `https://teialo.buchochelliq-labs.com/ns#scope`. That address is the
  same for everyone and never changes, so that files from different companies mean the
  same thing. Teialo never reads it. It opens a page built from this one, and
  `https://teialo.buchochelliq-labs.com/ns.ttl` has the terms as Turtle.
- `<base>source/`, `<base>claim/` and `<base>agent/` hold sources, statements
  and people, and `<base>export/` what a DCAT export adds. No id can be there, as its `/` is encoded. A statement is
  named by its [claim id](CLAIM-IDS.md), so sources that agree use one name,
  each in its own graph.

## SKOS alone

`teialo export --format skos` writes [SKOS](https://www.w3.org/TR/skos-reference/) in
[Turtle](https://www.w3.org/TR/turtle/), with the names above. It has the entities
whose type, or a type that is a kind of, maps to a SKOS class, and the things
with an address of their own that they link to. It says what is answered now,
without sources:

- A disagreement that a priority settles is written as settled. For one that is open,
  neither side is, except that a term gets one of its names.
- Predicates that map to no standard keep the team's own name.
- An alternative name that is also the preferred one is left out: SKOS does not
  allow both.

A `skos` source reads the same mappings the other way, from Turtle, N-Triples or
JSON-LD. Links said from the other side are turned round (`skos:narrower` to `skos:broader`,
`skos:hasTopConcept` to `skos:topConceptOf`), and a top concept is also in its scheme.
Without a `skos:prefLabel`, `rdfs:label` or `dcterms:title` gives the name, and
without a `skos:definition`, `dcterms:description`. A second definition is kept as
`skos:definition`, since a source has one definition in Teialo. An address under the workspace's
base is one of its own ids; any other is the id itself. An `xsd:date` is read
as text.

If your packs have several words for a term, the one with the standard's own name is
used, as `Dataset` is for `dcat:Dataset`; otherwise the term keeps its address until you
choose with `map`. A word is not used for a link to another type of thing than its
`range`: a glossary that is `dcterms:isPartOf` another is not `in_dataset`.

A blank node is read as [one text](#a-text-where-the-standard-has-a-thing) where
there is one. Not read, and counted in what sync says: other blank nodes, texts in other
languages, addresses that are neither web addresses nor URNs, and this page's
terms, which a glossary cannot set.

## DCAT alone

`teialo export --format dcat` writes [DCAT 3](https://www.w3.org/TR/vocab-dcat-3/) in
Turtle, by the same rules as SKOS above: what is answered now, and neither side of an
open disagreement. It has:

- The entities whose type maps to a DCAT class, and the things with an address of their
  own that they link to. Names and definitions are `dcterms:title` and
  `dcterms:description`.
- The terms they link to, as SKOS. Other terms are left out: export those as SKOS.
- `<base>export/catalog`, a `dcat:Catalog` for the export itself, named after your
  `[team]`. It lists every catalog that no other lists, with `dcat:catalog`, and
  every dataset that is in none and part of none. Each catalog keeps its own list.
- `<base>export/record/…`, a `dcat:CatalogRecord` for each entry and each source that
  describes it: `prov:wasDerivedFrom` the source, and `dcterms:modified` when that
  was last read, which is `prov:generatedAtTime` on the source.

`dcat:inCatalog` is turned round to `dcat:catalog`, `dcat:service`, `dcat:dataset` or
`dcat:resource` on the catalog, as DCAT asks. Where two of your types map to one
class, such as a table and a dataset, a thing also has your own type, so that it can be read back.
Links in your own words to something that is not in the file, such as a column, are left
out and counted.

A `dcat` source reads it as a `skos` source reads SKOS, and turns the same links round:
`dcat:dataset` and the like, `dcat:isDistributionOf`, `dcat:seriesMember` and
`dcterms:hasPart`. A distribution with an address, `dcat:accessURL` or else
`dcat:downloadURL`, becomes the text of `available_at` on its dataset, and the rest of it
qualifiers. What an export added under `<base>export/` and `<base>source/` is
passed over when the same workspace reads it.

## Data contracts as ODCS

`teialo export --format odcs` writes a draft contract in
[ODCS](https://bitol-io.github.io/open-data-contract-standard/latest/) 3.2.0 as YAML.
An `odcs` source reads versions 3.0 to 3.2, and later 3.x without what they added. A
pack says which of its words these are, with the
[`tables` behaviour](ARCHITECTURE.md#what-a-type-is-for); in the packs here:

| In a contract | Here |
|---|---|
| A table in `schema` | `DataAsset`; its id is `table:<contract id>.<name>` unless you have the table already |
| `properties`, at any depth | `has_column` to an `Attribute`, `<table>#<column>`; one inside another is `outer.inner` |
| `name`, `businessName`, `synonyms` | label, then aliases |
| `description` | definition |
| `physicalName`, with the server's database and schema | `relation`, if there is one server |
| `physicalType` | `asset_kind` of a table, `data_type` of a column; for a column without one, `logicalType` |
| `dataGranularityDescription` | `grain` |
| `primaryKey` with `primaryKeyPosition`, `unique` | `primary_key` and `unique_key`, with `basis: declared` |
| `relationships` of type `foreignKey` | `references`, with `from_columns`, `to_columns` and, from a custom property, `cardinality` |
| `team` | `owned_by`: the team's name, or before 3.1 the one person who is `owner` |
| `authoritativeDefinitions` of type `businessDefinition`, `glossary` or `ontology` | `represents`, where a source has that term |
| The custom property `teialoId` | the id of the table or column here |

- Where another source says the same of a table or column in other words, it is said once.
  Case, the usual synonyms of types, and a size only one side gives are no difference.
- A variable with a default (`${NAME:-value}`) has that value. One without is left out;
  Teialo never reads it from the environment.
- All else, such as quality rules, service levels, roles and prices, is left out, and sync
  counts it by name.

A written contract has neither side of an open disagreement, a team only if every
table has the same one, and no unique key of several columns, which ODCS cannot say.
Its relationships name columns as `table.column`, or by id where names are shared or
have a character ODCS does not allow there.

## Links as SSSOM

`teialo export --format sssom` writes the links between terms of different glossaries as
[SSSOM](https://mapping-commons.github.io/sssom/) 1.0, a table with tabs: one row for each
source that states a link. Which predicates are links is for the packs to say
([how](ARCHITECTURE.md#links-between-glossaries)).

| In Teialo | In the file |
|---|---|
| both terms, and the link | `subject_id`, `predicate_id`, `object_id`, with the standard term the link maps to |
| their names and glossaries | `subject_label`, `object_label`, `subject_source`, `object_source` |
| who reviewed it, or else who stated it | `reviewer_label`, `author_label` |
| why | `comment` |
| how it was made | `mapping_justification`: `semapv:ManualMappingCuration` for one that a person stated or reviewed, `semapv:UnspecifiedMatching` for a guess, or what the file it came from said |
| the qualifiers `confidence` and `mapping_date` | the columns of those names |

SSSOM has no place for when a link holds or for what was rejected; the command says
what it left out. Without `license` under `[export]`, the file says that none is given.

An `sssom` source reads the same columns. These rows are left out and counted: those that
say two terms do *not* match, those that found no match, and those about a text. A link
that no pack has a word for keeps its address as its name. A row whose
prefix is not declared, or a confidence that is not from 0 to 1, stops the sync of
that file, and the last good links are kept. What says who, how sure and why is
kept with each link; other columns are named in what sync says.

## Values

| In Teialo | In the export |
|---|---|
| text | a plain string |
| true or false, whole number, other number | `xsd:boolean`, `xsd:integer`, `xsd:double`, with the source's spelling |
| a list, a map or null | `rdf:JSON` |
| a date | `xsd:date` or `xsd:dateTime` if it is written as they require, else a string |

## What is not in it

- Facts that [`onto:scope`](#scope) limits, and everything about an entity that it
  limits. The command says how many. A file is read by whoever gets it.
  `teialo export --all --include-restricted` has them, each with its scope.
- What is not a fact. `teialo export --all` writes it beside the graph, in
  [`workspace.json`](#workspacejson).

## workspace.json

`teialo export --all` writes two files that hold everything: `graph.jsonld`, as specified
above, and `workspace.json`, for what is not a fact and still changes an answer. It is
plain JSON:

| Field | What it holds |
|---|---|
| `teialo`, `format` | `"workspace"`, and the version of this format: `1` |
| `exported_at` | When it was written |
| `resolution` | `mode`, and `priority`: the sources whose value wins a disagreement, first one first. With the mode `preserve`, or between sources that are not listed, no value wins |
| `sources` | Each source's `id`, its `role` and how many `facts` it has in `graph.jsonld`, so you can check that you read them all |
| `own_pack` | The `source` that the team writes its own facts in, the pack's `manifest`, and `accepted`: for the facts accepted from a proposal or read in code, by claim id, the `proposal`, when it was accepted, and the `evidence` (file, lines, commit, fingerprint) |
| `meanings` | For a word that [teams count differently](USAGE.md#words-teams-count-differently), the meaning this team chose |
| `layouts` | How the team arranged its pages, by type |
| `proposals` | Suggested facts, with their `status`: `pending`, `accepted` or `rejected`. `payload` is the fact, and why |
| `feedback` | What each team [said of another's facts](USAGE.md#saying-what-you-make-of-another-teams-facts), by source and claim id |
| `export`, `team` | The `[export]` and `[team]` settings, less the folder the teams share |

A claim id is the last part of a statement's address in `graph.jsonld`, and entity ids are as in Teialo.

`teialo restore` reads both files, and only as Teialo writes them. It checks each statement against its id
and the count of each source before it writes anything. Another program that writes facts
for Teialo should write one of the [source formats](USAGE.md) instead.

## Statements

The subject, predicate and object are `rdf:subject`, `rdf:predicate` and
`rdf:object`, always in the source's own terms. The rest:

### authority
How the fact came to be asserted: `reviewed`, `declared`, `observed`,
`inferred` or `proposed`. A proposed fact is not said to be true.

### qualifiers
What describes the statement itself, such as a relationship's cardinality: a
JSON object.

### valid_from
When the fact began to hold.

### valid_until
When it stopped holding; the moment itself is not included.

### locator
Where in the source it is, such as `concepts.yaml#concept:customer`.

### source_version
The version of the source it was read from, such as a commit.

### retrieved_at
When it was read from the source.

### rationale
Why it was recorded.

## Sources

### Source
The type of a source's graph.

### kind
What kind of source it is, such as `pack`, `git` or `command`.

### layer
Where its facts live: `central`, `repository` or `local`.

### version
The version of the whole source.

## Teialo's own ids

The types and predicates that ids starting with `onto:` stand for. In plain facts,
those with a standard term use it; statements always use these.

### Type
The type of a type.

### Predicate
The type of a predicate.

### type
What kind of thing an entity is.

### label
Its name.

### alias
Another name for it.

### definition
What it is, in words.

### subtype_of
The broader type of a type.

### cardinality
Whether a predicate has `one` value or `many`.

### range
The type of what a predicate points to, or `literal`.

### summary
Whether a predicate's value is part of an entity's one-line summary.

### behaviour
What a type's entities are for. See
[ARCHITECTURE.md](ARCHITECTURE.md#what-a-type-is-for).

### maps_to
The standard term a type or predicate is a case of.

### hidden_alias
A name to find a thing by that is not shown as one of its names, such as a common
misspelling. Exported as `skos:hiddenLabel`.

### scope
Who may read a fact, or everything about an entity. Never in an export.
