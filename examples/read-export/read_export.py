"""Read what `teialo export --all` wrote, without Teialo.

    pip install rdflib
    python read_export.py my-export concept:customer

Everything here comes from the files and from RDFLib, a standard RDF library:
which sources there are, how many facts each has, and what each says of one
thing. docs/VOCABULARY.md specifies the format.
"""

import json
import sys
from pathlib import Path
from urllib.parse import quote

from rdflib import RDF, SKOS, Dataset, Graph, Namespace

TEIALO = Namespace("https://teialo.buchochelliq-labs.com/ns#")


def iri(base, thing):
    """What names `thing` in the files: an address is its own name."""
    whole = thing.lower().startswith(("http://", "https://", "urn:"))
    return thing if whole else base + quote(thing, safe="-._~:")


def statements(graph):
    """The facts of one source, each with what is known about it."""
    for node in graph.subjects(RDF.type, RDF.Statement):
        yield {p: graph.value(node, p) for p in (RDF.subject, RDF.predicate, RDF.object, TEIALO.authority, TEIALO.rationale)}


def read(folder):
    """The sources of an export: name -> named graph, best first."""
    folder = Path(folder)
    data = Dataset()
    data.parse(folder / "graph.jsonld", format="json-ld")
    settings = json.loads((folder / "workspace.json").read_text(encoding="utf-8"))
    base = json.loads((folder / "graph.jsonld").read_text(encoding="utf-8"))["@context"]["id"]["@id"]
    sources = {s["id"]: data.graph(base + "source/" + quote(s["id"], safe="-._~:")) for s in settings["sources"]}
    order = settings["resolution"]["priority"]
    ranked = sorted(sources, key=lambda name: order.index(name) if name in order else len(order))
    for source in settings["sources"]:
        found = sum(1 for _ in statements(sources[source["id"]]))
        if found != source["facts"]:
            raise SystemExit(f"{source['id']} has {found} facts, and there should be {source['facts']}")
    # The same facts for other tools, where they fit.
    for name in ("glossary.ttl", "catalog.ttl"):
        if (folder / name).exists():
            Graph().parse(folder / name, format="turtle")
    return base, {name: sources[name] for name in ranked}


def main(folder, thing=None):
    base, sources = read(folder)
    for name, graph in sources.items():
        print(f"{name}: {sum(1 for _ in statements(graph))} facts, {len(set(graph.subjects(SKOS.prefLabel)))} names")
    if thing:
        for name, graph in sources.items():
            for fact in statements(graph):
                if str(fact[RDF.subject]) == iri(base, thing):
                    says = fact[RDF.object].removeprefix(base)
                    print(f"{name} says ({fact[TEIALO.authority]}): {fact[RDF.predicate].split('#')[-1].removeprefix(base)} = {says}")


if __name__ == "__main__":
    main(*sys.argv[1:])
