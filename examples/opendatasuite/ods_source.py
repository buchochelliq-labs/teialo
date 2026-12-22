#!/usr/bin/env python3
"""A dbt project, through OpenDataSuite (ODS), as a Teialo `command` source.

Runs `ods erd generate --json` and prints its assets, columns, keys and
relationships as Teialo's JSON lines (docs/PLUGINS.md, protocol 1). Needs only
Python 3 and `ods` (`pip install opendatasuite`). README.md shows the setup.

An asset's subject is its ODS node id (the dbt `unique_id`), and a column is
`<node id>#<column>`. ODS's evidence becomes authority, never upgraded: declared
stays declared, tested and joined are observed, and anything else is inferred.
The basis itself is kept as a qualifier. Lineage and impact stay in ODS.
"""

import argparse
import hashlib
import json
import os
import subprocess
import sys

ENVELOPE_MAJOR = 1  # ODS ADR-0003
ERD_SCHEMA = 1
AUTHORITY = {"declared": "declared", "tested": "observed", "joined": "observed"}


class OdsError(Exception):
    pass


def parse_envelope(stdout):
    """The ODS version and ERD in an ODS JSON envelope."""
    try:
        envelope = json.loads(stdout)
        major = envelope["schema_version"]["major"]
    except (ValueError, KeyError, TypeError) as e:
        raise OdsError(f"not an ODS JSON envelope: {e!r}")
    if major != ENVELOPE_MAJOR:
        raise OdsError(f"ODS envelope version {major} is not supported (expected {ENVELOPE_MAJOR}.x)")
    if envelope.get("result") is None:
        errors = [d for d in envelope.get("diagnostics") or [] if d.get("level") == "error"]
        messages = [f"{d.get('code', '')} {d.get('message', '')}" + (f" ({d['hint']})" if d.get("hint") else "") for d in errors]
        raise OdsError("; ".join(messages) or "ODS returned no result")
    try:
        erd = envelope["result"]["erd"]
        schema = erd["schema_version"]
    except (KeyError, TypeError) as e:
        raise OdsError(f"the ODS result has no ERD: {e!r}")
    if schema != ERD_SCHEMA:
        raise OdsError(f"ODS ERD schema {schema} is not supported (expected {ERD_SCHEMA})")
    return envelope.get("ods_version"), erd


def records(erd, ods_version):
    """The ERD as Teialo records."""

    def record(subject, predicate, authority="observed", evidence=(), qualifiers=None, **target):
        claim = {"subject": subject, "predicate": predicate, "object": target}
        if qualifiers:
            claim["qualifiers"] = qualifiers
        out = {"claim": claim, "authority": authority, "locator": f"ods:erd.generate#{subject}"}
        if ods_version:
            out["source_version"] = f"ods {ods_version}"
        if evidence:
            out["rationale"] = "; ".join(evidence)
        return out

    def key(asset, predicate, k):
        return record(asset, predicate, AUTHORITY.get(k["basis"], "inferred"), k["evidence"], {"basis": k["basis"]}, literal=k["columns"])

    for entity in erd["entities"]:
        asset = entity["id"]
        yield record(asset, "onto:type", entity="DataAsset")
        yield record(asset, "onto:label", literal=entity["name"])
        yield record(asset, "asset_kind", literal=entity["kind"])
        if entity.get("description") is not None:
            yield record(asset, "onto:definition", "declared", literal=entity["description"])
        if entity.get("relation") is not None:
            yield record(asset, "relation", literal=entity["relation"])
        for column in entity["columns"]:
            column_id = f"{asset}#{column['name']}"
            yield record(asset, "has_column", entity=column_id)
            yield record(column_id, "onto:type", entity="Attribute")
            yield record(column_id, "onto:label", literal=column["name"])
            if column.get("data_type") is not None:
                yield record(column_id, "data_type", literal=column["data_type"])
            if column.get("description") is not None:
                yield record(column_id, "onto:definition", "declared", literal=column["description"])
        if entity.get("primary_key"):
            yield key(asset, "primary_key", entity["primary_key"])
        for unique in entity["unique_keys"]:
            yield key(asset, "unique_key", unique)

    for r in erd["relationships"]:
        qualifiers = {name: r[name] for name in ("from_columns", "to_columns", "cardinality", "optional", "basis")}
        yield record(r["from"], "references", AUTHORITY.get(r["basis"], "inferred"), r["evidence"], qualifiers, entity=r["to"])


def main():
    parser = argparse.ArgumentParser(description="Print a dbt project's structure, from OpenDataSuite, as Teialo records.")
    parser.add_argument("--ods", default="ods", help="the ods executable (default: ods)")
    parser.add_argument("--project-dir", default=".", help="dbt project directory (default: the current one)")
    parser.add_argument("--target-dir", help="dbt target directory, relative to the current one (default: ODS's own)")
    parser.add_argument("--infer", action="store_true", help="include keys guessed from names, as inferred")
    args = parser.parse_args()

    command = [args.ods, "erd", "generate", "--all", "--format", "json", "--json"]
    if args.target_dir:
        command += ["--target-dir", os.path.abspath(args.target_dir)]
    if args.infer:
        command.append("--infer")
    try:
        # ODS prints an envelope even when it fails; it says why.
        stdout = subprocess.run(command, cwd=args.project_dir, stdout=subprocess.PIPE).stdout
    except OSError as e:
        sys.exit(f"cannot run `{args.ods}` (install OpenDataSuite: `pip install opendatasuite`): {e}")
    try:
        ods_version, erd = parse_envelope(stdout)
        lines = [{"protocol": 1, "version": f"sha256:{hashlib.sha256(stdout).hexdigest()}"}, *records(erd, ods_version)]
    except OdsError as e:
        sys.exit(str(e))
    except (KeyError, TypeError) as e:
        sys.exit(f"the ODS result is not as expected: {e!r}")
    for line in lines:
        print(json.dumps(line))


if __name__ == "__main__":
    main()
