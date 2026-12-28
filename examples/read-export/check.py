"""Prove, with a tool that is not Teialo, that nothing is lost on the way out
and back: `python check.py path/to/teialo`. CI runs it.

It takes a workspace out, reads that with RDFLib, restores it into an empty
folder, takes that out too, and compares the two graphs triple by triple.
"""

import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from rdflib import RDF, SKOS, Graph, Literal, URIRef
from rdflib.compare import graph_diff

import read_export
from read_export import TEIALO

REPO = Path(__file__).resolve().parents[2]
CONFIG = """
[export]
base = "https://data.example.com/"
[resolution]
mode = "priority"
priority = ["repo", "central"]
[[source]]
id = "central"
layer = "central"
kind = "pack"
path = "central"
[[source]]
id = "repo"
layer = "repository"
kind = "pack"
path = ".ontology"
"""
# A disagreement, an old fact, details, a list, and one that few may read.
MORE = """
claims:
  - { subject: concept:buyer, predicate: note, object: { literal: [1, 2.50, null] }, qualifiers: { region: EU }, rationale: "Ana's \\"rule\\"" }
  - { subject: concept:buyer, predicate: note, object: { literal: Old }, valid: { until: "2020-01-01" } }
  - { subject: concept:buyer, predicate: note, object: { literal: Hush }, qualifiers: { "onto:scope": group:finance } }
"""
OTHER = "entities: [{ id: concept:buyer, definition: Anyone who ever paid. }]\n"
# A source is read at a time, and a pack's files are written anew. The rest may not change.
MOVES = {TEIALO.retrieved_at, TEIALO.locator, TEIALO.source_version}


def graphs(folder):
    """The named graph of each source, without what may change."""
    out = {}
    for name, graph in read_export.read(folder)[1].items():
        out[name] = Graph()
        for triple in graph:
            if triple[1] not in MOVES:
                out[name].add(triple)
    return out


def main(teialo):
    def run(root, *args):
        done = subprocess.run([teialo, "--root", str(root), *args], capture_output=True, text=True)
        assert done.returncode == 0, f"teialo {args}: {done.stdout}{done.stderr}"
        return done.stderr

    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        first, back = tmp / "first", tmp / "back"
        shutil.copytree(REPO / "fixtures/catalog/.ontology", first / ".ontology")
        shutil.copytree(REPO / "packs/catalog-glossary", first / "central")
        (first / "teialo.toml").write_text(CONFIG)
        (first / ".ontology/more.yaml").write_text(MORE)
        (first / "central/other.yaml").write_text(OTHER)
        run(first, "sync")

        told = run(first, "export", "--all", "--yes", "--out", str(tmp / "open"))
        assert "concept:buyer note" in told, told
        assert not any("Hush" in f.read_text(encoding="utf-8") for f in (tmp / "open").iterdir())

        run(first, "export", "--all", "--include-restricted", "--yes", "--out", str(tmp / "one"))
        base, sources = read_export.read(tmp / "one")
        buyer = URIRef(read_export.iri(base, "concept:buyer"))
        definitions = {name: graph.value(buyer, SKOS.definition) for name, graph in sources.items()}
        assert list(definitions) == ["repo", "central"] and len(set(definitions.values())) == 2, definitions
        notes = [f[RDF.object] for f in read_export.statements(sources["repo"]) if f[RDF.predicate] == URIRef(base + "note")]
        assert len(notes) == 3 and Literal("Hush") in notes and Literal("Old") in notes, notes

        run(back, "restore", str(tmp / "one"))
        run(back, "export", "--all", "--include-restricted", "--yes", "--out", str(tmp / "two"))
        before, after = graphs(tmp / "one"), graphs(tmp / "two")
        assert before.keys() == after.keys()
        for name, graph in before.items():
            both, lost, new = graph_diff(graph, after[name])
            assert not len(lost) and not len(new), f"{name}: lost {list(lost)[:5]}, new {list(new)[:5]}"
        settings = [json.loads((tmp / n / "workspace.json").read_text()) for n in ("one", "two")]
        for each in settings:
            each.pop("exported_at")
        assert settings[0] == settings[1], settings
        print(f"{sum(map(len, before.values()))} statements out, back in and out again: the same")


if __name__ == "__main__":
    main(str(Path(sys.argv[1]).resolve()))
