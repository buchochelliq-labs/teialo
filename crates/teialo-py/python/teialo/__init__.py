"""Teialo: a team's facts, each with its source, as a graph your program can ask.

    import teialo

    cases = teialo.Graph([
        teialo.Claims("firm", layer="repository", claims=[
            teialo.is_a("matter:acme-v-globex", "Matter"),
            teialo.label("matter:acme-v-globex", "Acme v. Globex"),
            teialo.fact("matter:acme-v-globex", "court", "Chancery Division"),
            teialo.link("matter:acme-v-globex", "client", "party:acme"),
        ]),
    ])
    cases.entity("matter:acme-v-globex")["facts"]

A source is a `Claims`, a `Pack`, or any object of yours with `id`, `layer`
and a `fetch()` that gives claims. Where sources disagree, the one given
first wins, unless `priority` says otherwise.
"""

from __future__ import annotations

from os import PathLike, fspath
from typing import Any, Iterable, Optional

from ._teialo import Graph, TeialoError, __version__

__all__ = [
    "Claims",
    "Graph",
    "Pack",
    "TeialoError",
    "definition",
    "fact",
    "is_a",
    "label",
    "link",
    "__version__",
]

#: The predicates every graph has.
TYPE = "onto:type"
LABEL = "onto:label"
DEFINITION = "onto:definition"


def _claim(subject: str, predicate: str, extra: dict[str, Any], **object: Any) -> dict[str, Any]:
    return {"subject": subject, "predicate": predicate, **object, **{k: v for k, v in extra.items() if v is not None}}


def fact(subject: str, predicate: str, value: Any, **extra: Any) -> dict[str, Any]:
    """`subject` has `value` for `predicate`: text, a number, true or false.

    `extra` may give `valid_from`, `valid_until`, `qualifiers`, and the
    claim's own `authority`, `rationale` and `locator`.
    """
    return _claim(subject, predicate, extra, value=value)


def link(subject: str, predicate: str, entity: str, **extra: Any) -> dict[str, Any]:
    """`subject` is related to the entity `entity` by `predicate`."""
    return _claim(subject, predicate, extra, entity=entity)


def is_a(id: str, type_id: str, **extra: Any) -> dict[str, Any]:
    """`id` is of the type `type_id`."""
    return link(id, TYPE, type_id, **extra)


def label(id: str, text: str, **extra: Any) -> dict[str, Any]:
    """The name people use for `id`."""
    return fact(id, LABEL, text, **extra)


def definition(id: str, text: str, **extra: Any) -> dict[str, Any]:
    """What `id` means, in a sentence."""
    return fact(id, DEFINITION, text, **extra)


class Claims:
    """A source with the claims your program already holds.

    `layer` is `central`, `repository` or `local`. `authority` is what the
    claims are worth where one does not say (`declared`, `reviewed`,
    `observed`, `inferred` or `proposed`): by default the layer's, as for a
    pack. For facts that change, write a class of your own with `id`,
    `layer` and `fetch()`: it is asked again at every sync.
    """

    kind = "claims"

    def __init__(self, id: str, *, layer: str = "repository", authority: Optional[str] = None, claims: Iterable[dict[str, Any]] = ()):
        self.id = id
        self.layer = layer
        self.authority = authority
        self.claims = list(claims)

    def fetch(self) -> list[dict[str, Any]]:
        return self.claims


class Pack:
    """A pack as a source: its types, predicates and what the types are for,
    and any entities it states. Give the pack's YAML as `yaml`, or the
    directory it is in as `path`. `authority` is what the pack's YAML states
    is worth where a claim does not say; a directory says it in its
    `pack.toml`, so `authority` is not given with `path`.
    """

    def __init__(self, id: str, *, layer: str = "central", yaml: Optional[str] = None, path: "Optional[str | PathLike[str]]" = None, authority: Optional[str] = None):
        if (yaml is None) == (path is None):
            raise TypeError("a pack is given as `yaml` or as `path`")
        if path is not None and authority is not None:
            raise TypeError("a pack directory gives its authority in its `pack.toml`, not as `authority`")
        self.id = id
        self.layer = layer
        self.authority = authority
        self._pack_yaml = yaml
        self._pack_path = None if path is None else fspath(path)
