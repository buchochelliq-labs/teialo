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
`dcat`, `dcterms`, `org`, `prov`, `rdfs`, `schema` or `skos`, or a whole
`https://` address. A predicate whose `range` is `literal` uses its term for texts
and numbers only, and any other for links only. What no pack maps keeps the
team's own name.

The packs in this repository map:

| Pack | Mapped to |
|---|---|
| data-modelling | `BusinessConcept` → `skos:Concept`, `DataAsset` → `dcat:Dataset`, `refines` → `skos:broader`, `relates_to` → `skos:related`, `derived_from` → `prov:wasDerivedFrom` |
| catalog-glossary | As data-modelling, and `Glossary` → `skos:ConceptScheme`, `in_glossary` → `skos:inScheme`, `Catalog` → `dcat:Catalog`, `Dataset` → `dcat:Dataset`, `theme` → `dcat:theme`, `in_catalog` and `in_dataset` → `dcterms:isPartOf`, `replaced_by` → `dcterms:isReplacedBy`, `top_term_of` → `skos:topConceptOf`, `scope_note` → `skos:scopeNote`, `example` → `skos:example`, `code` → `skos:notation`, `same_as` → `skos:exactMatch`, `close_to` → `skos:closeMatch`, `broader_elsewhere`, `narrower_elsewhere` and `related_elsewhere` → `skos:broadMatch`, `skos:narrowMatch` and `skos:relatedMatch` |
| software-architecture | `Term` → `skos:Concept`, `depends_on` → `dcterms:requires`, `supersedes` → `dcterms:replaces` |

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
  and people. No id can be there, as its `/` is encoded. A statement is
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
as text. Not read, and counted in what sync says: blank nodes, texts in other
languages, addresses that are neither web addresses nor URNs, and this page's
terms, which a glossary cannot set.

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
- Pending proposals on this machine, the team's choice between
  [meanings](USAGE.md#words-teams-count-differently), page layouts, and the settings in
  `teialo.toml`, such as which source wins a disagreement.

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
