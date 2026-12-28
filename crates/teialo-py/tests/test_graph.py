"""The Python package as a program uses it."""

import json
import threading
from pathlib import Path

import pytest

import teialo

NOW = "2025-01-01T00:00:00Z"
PACK = (Path(__file__).parents[3] / "examples/fixture-api/legal-case.yaml").read_text()
MATTER = "matter:acme-v-globex"


def firm(*more):
    return teialo.Claims(
        "firm",
        layer="repository",
        authority="reviewed",
        claims=[
            teialo.is_a(MATTER, "Matter"),
            teialo.label(MATTER, "Acme v. Globex"),
            teialo.fact(MATTER, "court", "Chancery Division"),
            teialo.link(MATTER, "client", "party:acme"),
            teialo.is_a("party:acme", "Party"),
            teialo.label("party:acme", "Acme Ltd"),
            *more,
        ],
    )


def test_a_graph_answers_with_each_facts_source():
    cases = teialo.Graph([firm()], now=NOW)
    entity = cases.entity(MATTER)
    assert entity["found"] and entity["label"] == "Acme v. Globex" and entity["types"] == ["Matter"]
    assert entity["facts"] == ["client → party:acme [firm reviewed]", "court: Chancery Division [firm reviewed]"]
    assert cases.value(MATTER, "court") == "Chancery Division"
    assert cases.value(MATTER, "client") == "party:acme"
    assert cases.value(MATTER, "judge") is None and cases.values("matter:none", "court") == []
    assert cases.search("acme")["hits"][0]["id"] in (MATTER, "party:acme")
    assert cases.status()["sources"][0]["synced_at"] == NOW
    assert cases.view("matter:none") is None
    assert cases.view(MATTER)["id"] == MATTER


def test_the_source_given_first_wins_unless_a_priority_says_otherwise():
    court_list = teialo.Claims("court-list", layer="central", claims=[teialo.fact(MATTER, "court", "King's Bench Division")])
    assert teialo.Graph([firm(), court_list]).value(MATTER, "court") == "Chancery Division"
    turned = teialo.Graph([firm(), court_list], priority=["court-list", "firm"])
    assert turned.value(MATTER, "court") == "King's Bench Division"
    # Both are kept, and the answer says which source said what.
    facts = "\n".join(turned.entity(MATTER)["facts"])
    assert "Chancery Division" in facts and "[court-list declared]" in facts


def test_a_pack_says_what_its_types_are_for():
    cases = teialo.Graph(
        [
            firm(
                teialo.is_a("direction:pagination", "PracticeDirection"),
                teialo.definition("direction:pagination", "A bundle is paginated continuously."),
                teialo.is_a("deadline:disclosure", "Deadline"),
                teialo.fact("deadline:disclosure", "falls_on", "2025-02-14"),
                teialo.link("deadline:disclosure", "binds", MATTER),
                teialo.is_a("deadline:acknowledgment", "Deadline"),
                teialo.fact("deadline:acknowledgment", "status", "met"),
                teialo.link("deadline:acknowledgment", "binds", MATTER),
            ),
            teialo.Pack("legal-case", yaml=PACK),
        ],
        now=NOW,
    )
    context = cases.context([MATTER])
    assert context["known_issues"] == ["deadline:disclosure (open, falls on 2025-02-14) binds matter:acme-v-globex [firm reviewed]"]
    assert context["team_standards"] == ["direction:pagination: A bundle is paginated continuously. [firm reviewed]"]
    digest = cases.digest()
    assert "## Deadlines" in digest and "## Matters" in digest
    assert len(cases.digest(style="index", max_chars=1500)) < len(digest)
    pages = cases.wiki_pages()
    assert "## Open deadlines" in pages["matters/matter-acme-v-globex.md"]
    assert cases.overview()["types"]


def test_the_graph_can_be_taken_out_as_json_ld():
    cases = teialo.Graph([firm()])
    everything = json.loads(cases.export_jsonld(base="https://firm.example/"))
    assert [graph["@id"] for graph in everything["@graph"]] == ["source:firm"]
    assert everything["@context"]["id"]["@id"] == "https://firm.example/"
    with pytest.raises(teialo.TeialoError, match="no synced source"):
        cases.export_jsonld(sources=["nope"])


def test_everything_goes_out_and_comes_back(tmp_path):
    cases = teialo.Graph([firm()])
    plan = cases.take_out(tmp_path / "out", base="https://firm.example/")
    assert [f["name"] for f in plan["files"]][:3] == ["README.md", "graph.jsonld", "workspace.json"]
    with pytest.raises(teialo.TeialoError, match="is not empty"):
        cases.take_out(tmp_path / "out")
    back = teialo.Graph.restore(tmp_path / "out", tmp_path / "new")
    assert back.wiki_pages().keys() == cases.wiki_pages().keys()
    assert json.loads(back.export_jsonld())["@graph"][0]["@graph"] == json.loads(cases.export_jsonld())["@graph"][0]["@graph"]


def test_terms_of_two_glossaries_are_linked(tmp_path):
    words = (
        "types: [{ id: Term, maps_to: 'skos:Concept' }]\n"
        "predicates: [{ id: same_as, maps_to: 'skos:exactMatch', cardinality: many }]\n"
        "behaviours: [{ section: Terms, types: [Term], glossary: {}, links: { same: same_as } }]\n"
        "entities: [{ id: 'a:churn', type: Term, label: Churn }]\n"
    )
    (tmp_path / "own").mkdir()
    (tmp_path / "own/pack.yaml").write_text(words)
    (tmp_path / "other").mkdir()
    (tmp_path / "other/pack.yaml").write_text("entities: [{ id: 'b:churn', type: Term, label: churn }]\n")
    source = '[[source]]\nid = "{0}"\nlayer = "{1}"\nkind = "pack"\npath = "{0}"\n'
    (tmp_path / "teialo.toml").write_text(source.format("own", "repository") + source.format("other", "central"))
    graph = teialo.Graph.open(tmp_path)
    graph.sync()
    [digest] = graph.suggest_links()
    link = graph.pending_proposals()[0]["link"]
    assert [link["from"]["id"], link["to"]["id"]] == ["a:churn", "b:churn"]
    with pytest.raises(ValueError):
        graph.accept_proposal(digest, "Ada", link="equal")
    graph.accept_proposal(digest, "Ada", link="same")
    assert graph.links()[0]["confirmed"]
    text, report = graph.export_sssom(base="https://firm.example/")
    assert "skos:exactMatch" in text and report["links"] == 1


def test_a_glossary_goes_out_as_skos():
    schema = "types: [{ id: Term, maps_to: 'skos:Concept' }]\nentities: [{ id: churn, type: Term, label: Churn, properties: { owner: Ann } }]\n"
    text, report = teialo.Graph([teialo.Pack("words", yaml=schema)]).export_skos(base="https://firm.example/")
    assert '<https://firm.example/churn>\n    a skos:Concept ;\n    skos:prefLabel "Churn" ;' in text
    assert (report["terms"], report["own_words"]) == (1, {"owner": 1})


def test_a_catalog_goes_out_as_dcat():
    schema = """
types: [{ id: Table, maps_to: 'dcat:Dataset' }]
predicates: [{ id: at, range: literal, maps_to: 'dcat:distribution' }]
entities: [{ id: trips, type: Table, label: Trips, properties: { at: 'https://data.example/trips' } }]
"""
    text, report = teialo.Graph([teialo.Pack("words", yaml=schema)]).export_dcat(base="https://firm.example/")
    assert "dcat:distribution [ a dcat:Distribution ; dcat:accessURL <https://data.example/trips> ]" in text
    assert (report["datasets"], report["catalogs"], report["own_words"]) == (1, 0, {})


def test_a_pack_can_be_a_directory(tmp_path):
    (tmp_path / "schema.yaml").write_text(PACK)
    cases = teialo.Graph([firm(), teialo.Pack("legal-case", path=tmp_path)])
    assert "## Matters" in cases.digest()
    with pytest.raises(TypeError, match="`yaml` or as `path`"):
        teialo.Pack("legal-case")


ENTITY = "\nentities:\n  - id: matter:acme-v-globex\n    type: Matter\n    properties: { court: Chancery Division }\n"


def test_a_packs_authority_is_never_dropped_without_a_word(tmp_path):
    stated = teialo.Graph([teialo.Pack("legal-case", layer="repository", authority="observed", yaml=PACK + ENTITY)])
    assert "court: Chancery Division [legal-case observed]" in stated.entity(MATTER)["facts"]

    # A directory says it in its pack.toml; `authority=` with `path=` is refused.
    (tmp_path / "schema.yaml").write_text(PACK + ENTITY)
    (tmp_path / "pack.toml").write_text('name = "legal-case"\nauthority = "observed"\n')
    directory = teialo.Graph([teialo.Pack("legal-case", layer="repository", path=tmp_path)])
    assert "court: Chancery Division [legal-case observed]" in directory.entity(MATTER)["facts"]
    with pytest.raises(TypeError, match="pack.toml"):
        teialo.Pack("legal-case", path=tmp_path, authority="observed")
    # An object that only looks like a Pack is refused the same way.
    lookalike = type("P", (), {"id": "p", "layer": "central", "authority": "observed", "_pack_yaml": None, "_pack_path": str(tmp_path)})()
    with pytest.raises(TypeError, match="pack.toml"):
        teialo.Graph([lookalike])


class Docket:
    """A source of the program's own: asked again at every sync."""

    id, layer = "docket", "central"

    def __init__(self):
        self.hearings = {MATTER: "2025-03-01"}
        self.broken = False

    def fetch(self):
        if self.broken:
            raise RuntimeError("the docket is down")
        for matter, date in self.hearings.items():
            yield teialo.fact(matter, "next_hearing", date)


def test_a_source_of_your_own_is_asked_again_at_every_sync():
    docket = Docket()
    cases = teialo.Graph([docket])
    assert cases.value(MATTER, "next_hearing") == "2025-03-01"
    assert cases.entity(MATTER)["facts"] == ["next_hearing: 2025-03-01 [docket declared]"]

    docket.hearings[MATTER] = "2025-04-09"
    assert cases.value(MATTER, "next_hearing") == "2025-03-01", "nothing changes until a sync"
    assert [r["outcome"] for r in cases.sync()] == ["synced"]
    assert cases.value(MATTER, "next_hearing") == "2025-04-09"

    # A source that fails keeps the facts it had, and the report says why.
    docket.broken = True
    (report,) = cases.sync()
    assert report["outcome"] == "failed" and "the docket is down" in report["error"]
    assert cases.value(MATTER, "next_hearing") == "2025-04-09"


def test_a_graph_whose_source_fails_at_first_is_not_built():
    docket = Docket()
    docket.broken = True
    with pytest.raises(teialo.TeialoError, match="the docket is down") as failed:
        teialo.Graph([docket])
    assert failed.value.code == "config"
    # Without the first sync, the graph is built and holds nothing yet.
    assert teialo.Graph([docket], sync=False).value(MATTER, "next_hearing") is None


def test_a_fact_holds_for_its_time():
    counsel = [
        teialo.link(MATTER, "counsel", "party:old-chambers", valid_until="2024-06-30T00:00:00Z"),
        teialo.link(MATTER, "counsel", "party:new-chambers"),
    ]
    assert len(teialo.Graph([teialo.Claims("firm", claims=counsel)], now="2024-03-01T00:00:00Z").values(MATTER, "counsel")) == 2
    assert teialo.Graph([teialo.Claims("firm", claims=counsel)], now=NOW).values(MATTER, "counsel") == ["party:new-chambers"]


@pytest.mark.parametrize(
    "claim, says",
    [
        ({"subject": MATTER, "predicate": "court"}, "needs `subject`, `predicate` and `value` or `entity`"),
        ({"subject": MATTER, "predicate": "court", "value": "a", "entity": "b"}, "not both"),
        ({"subject": MATTER, "predicate": "court", "value": "a", "colour": "red"}, "a claim has no `colour`"),
        ({"subject": MATTER, "predicate": "court", "value": object()}, "cannot be given to Teialo"),
        ({"subject": MATTER, "predicate": "court", "value": "a", "authority": "certain"}, "`certain` is not an authority"),
        ("court: Chancery", "a claim is a dict"),
    ],
)
def test_a_claim_that_is_wrong_is_refused_with_the_reason(claim, says):
    with pytest.raises(teialo.TeialoError, match=says):
        teialo.Graph([teialo.Claims("firm", claims=[claim])])


def test_what_is_wrong_with_a_request_or_a_source_is_said():
    cases = teialo.Graph([firm()])
    with pytest.raises(TypeError, match="colour"):
        cases.search("acme", colour="red")
    with pytest.raises(ValueError, match="unknown variant `everything`"):
        cases.context([MATTER], known_issues="everything")
    with pytest.raises(ValueError, match="not a digest style"):
        cases.digest(style="short")
    with pytest.raises(ValueError, match="`shared` is not a layer"):
        teialo.Graph([teialo.Claims("firm", layer="shared")])
    with pytest.raises(TypeError, match="has no `fetch"):
        teialo.Graph([type("NoFetch", (), {"id": "x", "layer": "local"})()])
    with pytest.raises(teialo.TeialoError) as refused:
        teialo.Graph([teialo.Pack("legal-case", yaml="behaviours:\n  - section: Matters\n")])
    assert "a behaviour needs `types`" in str(refused.value)


def workspace(root):
    (root / "pack").mkdir()
    (root / "pack" / "schema.yaml").write_text(PACK + "\nentities:\n  - id: matter:acme-v-globex\n    type: Matter\n    label: Acme v. Globex\n    properties: { court: Chancery Division }\n")
    (root / "teialo.toml").write_text('[resolution]\nmode = "priority"\npriority = ["firm"]\n\n[[source]]\nid = "firm"\nlayer = "repository"\nkind = "pack"\npath = "pack"\n')
    cases = teialo.Graph.open(root)
    assert [r["outcome"] for r in cases.sync()] == ["synced"]
    return cases


def test_a_proposal_waits_for_a_person(tmp_path):
    cases = workspace(tmp_path)
    with pytest.raises(teialo.TeialoError) as refused:
        cases.propose(MATTER, "court", value="Commercial Court", rationale="")
    assert refused.value.code == "invalid_request"
    with pytest.raises(TypeError, match="a `value` or an `entity`"):
        cases.propose(MATTER, "court", rationale="The clerk said so.")

    proposal = cases.propose(MATTER, "court", value="Commercial Court", rationale="The clerk said so on the phone.")
    assert proposal["status"] == "pending"
    (pending,) = cases.pending_proposals()
    assert pending["digest"] == proposal["digest"] and pending["request"]["object"] == {"literal": "Commercial Court"}
    assert cases.value(MATTER, "court") == "Chancery Division", "pending is not a fact"
    cases.reject_proposal(proposal["digest"])
    assert cases.pending_proposals() == []

    # Accepted, it is written to the team's pack and is a fact from then on.
    again = cases.propose(MATTER, "judge", value="Master Lee", rationale="From the notice of hearing.")
    written = cases.accept_proposal(again["digest"], "a.clerk")
    assert Path(written).name == "accepted.yaml" and "Master Lee" in (tmp_path / "pack" / "accepted.yaml").read_text()
    assert cases.value(MATTER, "judge") == "Master Lee"


def test_a_fact_read_in_code_keeps_its_lines(tmp_path):
    cases = workspace(tmp_path)
    code = tmp_path / "fees.sql"
    code.write_text("select *\nfrom fees\nwhere not waived\n")
    here = [{"file": "fees.sql", "lines": "3", "basis": "stated"}]
    proposal = cases.propose(MATTER, "fee_rule", value="Waived fees are left out.", rationale="The filter leaves them out.", evidence=here)
    (pending,) = cases.pending_proposals()
    assert pending["code"][0]["text"] == ["where not waived"] and pending["code"][0]["state"] == "unchanged"
    cases.accept_proposal(proposal["digest"], "a.clerk", value="Fees that were waived are left out.")
    assert cases.value(MATTER, "fee_rule") == "Fees that were waived are left out."

    code.write_text("select *\nfrom fees\nwhere not waived and paid\n")
    (fact,) = cases.cited()
    assert fact["code"][0]["state"] == "changed"
    cases.confirm_cited(fact["id"], "a.clerk")
    assert cases.cited()[0]["code"][0]["state"] == "unchanged"


def test_a_graph_in_memory_has_nowhere_to_write_a_proposal():
    with pytest.raises(teialo.TeialoError, match="no repository-layer pack source"):
        teialo.Graph([firm()]).propose(MATTER, "court", value="Commercial Court", rationale="The clerk said so.")


def test_a_reader_sees_what_their_scopes_allow():
    cases = teialo.Graph(
        [
            firm(
                teialo.fact(MATTER, "settlement_offer", "£2m", qualifiers={"onto:scope": "partners"}),
            )
        ]
    )
    assert cases.value(MATTER, "settlement_offer") == "£2m"
    clerk = cases.for_reader([])
    assert clerk.value(MATTER, "settlement_offer") is None and clerk.withheld() == 1
    assert clerk.value(MATTER, "court") == "Chancery Division"
    assert cases.for_reader(["partners"]).value(MATTER, "settlement_offer") == "£2m"


def test_a_workspace_directory_is_read_as_the_command_reads_it(tmp_path):
    cases = workspace(tmp_path)
    assert cases.entity(MATTER)["label"] == "Acme v. Globex"
    # The records are on disk: a graph opened again has them without a sync.
    assert teialo.Graph.open(tmp_path).entity(MATTER)["found"]
    with pytest.raises(teialo.TeialoError) as missing:
        teialo.Graph.open(tmp_path / "nowhere")
    assert missing.value.code == "config"


def test_a_graph_is_shared_between_threads():
    docket = Docket()
    cases = teialo.Graph([firm(), docket])
    seen, errors = [], []

    def ask(n):
        try:
            for _ in range(20):
                if n % 2:
                    cases.sync()
                seen.append(cases.entity(MATTER)["found"])
        except Exception as error:  # noqa: BLE001
            errors.append(error)

    threads = [threading.Thread(target=ask, args=(n,)) for n in range(8)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join(timeout=60)
    assert not errors and len(seen) == 160 and all(seen)


def test_one_fact_written_two_ways_is_agreement():
    def source(name, seats, since):
        return teialo.Claims(name, claims=[{**teialo.fact(MATTER, "seats", seats), "valid_from": since}])

    cases = teialo.Graph([source("a", 5, "2020-01-01"), source("b", 5.0, "2020-01-01T00:00:00Z")], now=NOW)
    (seats,) = [p for p in cases.view(MATTER)["properties"] if p["predicate"] == "seats"]
    assert "conflict" not in seats and [s["source_id"] for s in seats["values"][0]["sources"]] == ["a", "b"]


def test_a_word_can_mean_something_else_to_each_team(tmp_path):
    shared = teialo.Pack(
        "shared",
        yaml="""
behaviours: [{ section: Words, types: [Term], meanings: { of: meaning_of, default: usual } }]
entities:
  - { id: term:case, type: Term, relations: [{ predicate: usual, target: term:claim }] }
  - { id: term:claim, type: Term, definition: One claim at court., relations: [{ predicate: meaning_of, target: term:case }] }
  - { id: term:client-file, type: Term, definition: All work for a client., relations: [{ predicate: meaning_of, target: term:case }] }
""",
    )
    assert teialo.Graph([shared]).meanings()[0]["use"] == "term:claim"
    ours = teialo.Graph([shared], meanings={"term:case": "term:client-file"})
    word = ours.entity("term:case")["meanings"][0]
    assert (word["use"], word["why"]) == ("term:client-file", "this team's choice")
    assert any("One claim at court" in line for line in word["meanings"])
    # A graph in memory has no pack to keep a choice in.
    with pytest.raises(teialo.TeialoError):
        ours.choose_meaning("term:case", "term:claim")


def test_tables_become_a_draft_contract():
    packs = Path(__file__).parents[3]
    graph = teialo.Graph(
        [teialo.Pack("words", path=str(packs / "packs/catalog-glossary")), teialo.Pack("team", path=str(packs / "fixtures/catalog/.ontology"), layer="repository")]
    )
    text, report = graph.export_odcs(["orders"], base="https://firm.example/")
    assert "status: draft" in text and "name: net_amount" in text and "name: accounts" not in text
    assert (report["tables"], report["columns"], report["terms"]) == (1, 2, 2) and report["to_finish"]
