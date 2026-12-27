#!/usr/bin/env python3
"""Build the site that Teialo's vocabulary terms point to.

    python3 site/build.py OUT

Writes OUT/ns.html, which GitHub Pages serves at /ns, OUT/ns.ttl and
OUT/index.html. The terms are the `###` headings of docs/VOCABULARY.md, and
their address is the one the export writes. Standard library only.
"""

import html
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REPO = "https://github.com/buchochelliq-labs/teialo"
DOCS = f"{REPO}/blob/main/docs/"
SECTIONS = ["Statements", "Sources", "Teialo's own ids"]
INLINE = re.compile(r"`([^`]+)`|\[([^\]]+)\]\(([^)]+)\)")

TITLE = "Teialo's vocabulary"
ABOUT = "A lightweight, provenance-preserving knowledge graph for LLM context."

PAGE = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<meta name="description" content="{about}">
{head}<style>
:root {{ color-scheme: light dark; --ink: #14183a; --soft: #555b7a; --line: #d9dcea; --link: #1c3fd7; --mark: #eef0fd; --paper: #fff }}
@media (prefers-color-scheme: dark) {{ :root {{ --ink: #e9ebf7; --soft: #a9aecb; --line: #343a5e; --link: #9db1ff; --mark: #23294f; --paper: #11142c }} }}
body {{ margin: 0; background: var(--paper); color: var(--ink); font: 1rem/1.6 system-ui, sans-serif }}
main {{ max-width: 44rem; margin: 0 auto; padding: 3rem 1.25rem 6rem }}
h1 {{ font-size: 2rem; line-height: 1.2; margin: 0 0 .5rem }}
h2 {{ margin: 3rem 0 .25rem; font-size: 1.35rem }}
a {{ color: var(--link) }}
code {{ font: .92em ui-monospace, monospace; overflow-wrap: anywhere }}
dl {{ margin: 1rem 0 0 }}
.term {{ border-top: 1px solid var(--line); padding: .9rem .75rem; margin: 0 -.75rem; scroll-margin-top: 1rem }}
.term:target {{ background: var(--mark) }}
dt {{ font-weight: 650 }}
dt a {{ color: inherit; text-decoration-color: var(--line) }}
dt span {{ color: var(--soft); font-weight: 400; font-size: .9rem }}
dd {{ margin: .15rem 0 0 }}
.soft {{ color: var(--soft) }}
</style>
</head>
<body>
<main>
{body}
</main>
</body>
</html>
"""


def namespace():
    source = (ROOT / "crates/teialo-workspace/src/export.rs").read_text("utf-8")
    return re.search(r'pub const NS: &str = "([^"]+)";', source)[1]


def link(target):
    if target.startswith("https://"):
        return target
    return f"{DOCS}VOCABULARY.md{target}" if target.startswith("#") else DOCS + target


def rich(text):
    """One paragraph of Markdown, as HTML."""
    out, end = [], 0
    for m in INLINE.finditer(text):
        out.append(html.escape(text[end : m.start()]))
        code, label, target = m.groups()
        out.append(f"<code>{html.escape(code)}</code>" if code else f'<a href="{html.escape(link(target))}">{html.escape(label)}</a>')
        end = m.end()
    return "".join(out) + html.escape(text[end:])


def plain(text):
    return INLINE.sub(lambda m: m[1] or m[2], text)


def sections():
    """Each section's name, introduction and terms with what they mean."""
    text = (ROOT / "docs/VOCABULARY.md").read_text("utf-8")
    parts = {name: body for name, body in re.findall(r"^## ([^\n]+)\n(.*?)(?=^## |\Z)", text, re.M | re.S)}
    flat = lambda body: " ".join(body.split())
    for name in SECTIONS:
        intro, *terms = re.split(r"^### ", parts[name], flags=re.M)
        found = [(term.strip(), flat(body)) for term, _, body in (t.partition("\n") for t in terms)]
        for term, meaning in found:
            if not re.fullmatch(r"[A-Za-z_]+", term) or not meaning:
                sys.exit(f"docs/VOCABULARY.md: `{term}` needs a name in letters and a description")
        yield name, flat(intro), found


def is_class(term):
    return term[0].isupper()


def vocabulary_page(ns, parts):
    body = [
        f"<h1>{TITLE}</h1>",
        f'<p>The terms of its own that <a href="{REPO}">Teialo</a> uses in the files it exports. '
        f'<a href="{DOCS}VOCABULARY.md">How an export is made up</a> says where each one goes. For tools: <a href="ns.ttl">as Turtle</a>.</p>',
        f'<p class="soft">Each is <code>{ns}</code> and its name. That never changes.</p>',
    ]
    for name, intro, terms in parts:
        body.append(f"<h2>{html.escape(name)}</h2>\n<p>{rich(intro)}</p>" if intro else f"<h2>{html.escape(name)}</h2>")
        body.append("<dl>")
        for term, meaning in terms:
            kind = "class" if is_class(term) else "property"
            body.append(f'<div class="term" id="{term}"><dt><a href="#{term}"><code>{term}</code></a> <span>{kind}</span></dt><dd>{rich(meaning)}</dd></div>')
        body.append("</dl>")
    return PAGE.format(
        title=TITLE,
        about="The terms Teialo uses in the files it exports.",
        head='<link rel="alternate" type="text/turtle" href="ns.ttl">\n',
        body="\n".join(body),
    )


def turtle(ns, parts):
    # A JSON string is a valid Turtle string.
    text = lambda value: json.dumps(value, ensure_ascii=False) + "@en"
    out = [
        f"@prefix teialo: <{ns}> .",
        "@prefix owl: <http://www.w3.org/2002/07/owl#> .",
        "@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .",
        "@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .",
        "",
        f'<{ns.rstrip("#")}> a owl:Ontology ;\n    rdfs:label {text(TITLE)} .',
    ]
    for _, _, terms in parts:
        for term, meaning in terms:
            kind = "rdfs:Class" if is_class(term) else "rdf:Property"
            name = term.replace("_", " ")
            out.append(
                f"\nteialo:{term} a {kind} ;\n    rdfs:label {text(name)} ;\n    rdfs:comment {text(plain(meaning))} ;\n"
                f'    rdfs:isDefinedBy <{ns.rstrip("#")}> .'
            )
    return "\n".join(out) + "\n"


def home():
    body = [
        "<h1>Teialo</h1>",
        f"<p>{ABOUT}</p>",
        f'<ul><li><a href="{REPO}">Source and documentation</a></li><li><a href="ns">The vocabulary of its exports</a></li></ul>',
    ]
    return PAGE.format(title="Teialo", about=ABOUT, head="", body="\n".join(body))


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    out, ns, parts = Path(sys.argv[1]), namespace(), list(sections())
    names = [term for _, _, terms in parts for term, _ in terms]
    if len(names) != len(set(names)):
        sys.exit("docs/VOCABULARY.md describes a term twice")
    out.mkdir(parents=True, exist_ok=True)
    for name, text in [("ns.html", vocabulary_page(ns, parts)), ("ns.ttl", turtle(ns, parts)), ("index.html", home())]:
        (out / name).write_text(text, "utf-8")
    print(f"{len(names)} terms of {ns} in {out}")


main()
