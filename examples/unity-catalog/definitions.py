#!/usr/bin/env python3
"""Copy Unity Catalog view definitions to this machine, for an agent to read.

    python3 definitions.py --profile <profile> main.sales [main.finance ...]

Runs `databricks tables list` as you, so it copies only what you may see, and
writes each view, metric view, materialized view and streaming table to
`.teialo/definitions/unity-catalog/<catalog>.<schema>/<name>.sql`. It copies
definitions and comments, never rows. Needs only Python 3 and the Databricks CLI.
README.md shows the setup.
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

KINDS = {"VIEW", "METRIC_VIEW", "MATERIALIZED_VIEW", "STREAMING_TABLE"}
# Names become file names. Anything else is reported, not guessed at.
SAFE = re.compile(r"[\w][\w $@+=-]*(\.[\w $@+=-]+)*\Z")


class ReadError(Exception):
    pass


def tables(binary, profile, schema):
    """The tables of `catalog.schema`, as the Databricks CLI lists them."""
    catalog, _, name = schema.partition(".")
    if not (SAFE.match(catalog) and SAFE.match(name) and "." not in name):
        raise ReadError(f"`{schema}` is not catalog.schema")
    command = [binary, "tables", "list", catalog, name, "--profile", profile, "--output", "json"]
    try:
        run = subprocess.run(command, capture_output=True, text=True, timeout=300)
    except FileNotFoundError:
        raise ReadError("the Databricks CLI was not found: install it, or name it with --databricks")
    except subprocess.TimeoutExpired:
        raise ReadError(f"listing {schema} took more than 5 minutes")
    if run.returncode != 0:
        raise ReadError(f"{schema}: {run.stderr.strip()[:500] or 'databricks failed'}")
    try:
        listed = json.loads(run.stdout or "[]")
    except ValueError:
        raise ReadError(f"{schema}: the Databricks CLI did not answer with JSON")
    # The API's own answer wraps the list; the CLI gives the list alone.
    listed = listed.get("tables") if isinstance(listed, dict) else listed
    if not isinstance(listed, list):
        raise ReadError(f"{schema}: the Databricks CLI gave something other than a list of tables")
    return listed


def comment(text):
    return " ".join(str(text).split())


def body(table):
    """A definition as a file: its name and comments, then its text."""
    lines = [f"-- {table['catalog_name']}.{table['schema_name']}.{table['name']} ({table['table_type']})"]
    if table.get("comment"):
        lines.append(f"-- Comment: {comment(table['comment'])}")
    for column in table.get("columns") or []:
        if column.get("comment"):
            lines.append(f"-- Column {comment(column.get('name'))}: {comment(column['comment'])}")
    return "\n".join(lines) + "\n" + table["view_definition"].strip() + "\n"


def write(folder, files):
    """Replace `folder` with `files`, only once they are all written."""
    parent = os.path.dirname(folder)
    os.makedirs(parent, exist_ok=True)
    new = tempfile.mkdtemp(prefix=".new-", dir=parent)
    try:
        for name, text in files.items():
            with open(os.path.join(new, name), "w", encoding="utf-8") as f:
                f.write(text)
        old = None
        if os.path.isdir(folder):
            old = tempfile.mkdtemp(prefix=".old-", dir=parent)
            os.rename(folder, os.path.join(old, "was"))
        os.rename(new, folder)
        if old:
            shutil.rmtree(old)
    except BaseException:
        shutil.rmtree(new, ignore_errors=True)
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("schemas", nargs="+", metavar="catalog.schema")
    parser.add_argument("--profile", required=True, help="the Databricks CLI profile to sign in with; never chosen for you")
    parser.add_argument("--root", default=".", help="the folder of teialo.toml")
    parser.add_argument("--databricks", default="databricks", help="the Databricks CLI")
    args = parser.parse_args()
    if not os.path.isfile(os.path.join(args.root, "teialo.toml")):
        sys.exit(f"there is no teialo.toml in {os.path.abspath(args.root)}")
    home = os.path.join(args.root, ".teialo", "definitions")
    os.makedirs(home, exist_ok=True)
    # Never committed: others may not have your access.
    with open(os.path.join(home, ".gitignore"), "w", encoding="utf-8") as f:
        f.write("*\n")

    failed = False
    for schema in dict.fromkeys(args.schemas):
        try:
            files, hidden, skipped = {}, [], []
            for table in tables(args.databricks, args.profile, schema):
                if table.get("table_type") not in KINDS:
                    continue
                name = str(table.get("name", ""))
                if not (table.get("view_definition") or "").strip():
                    hidden.append(name)
                elif not SAFE.match(name):
                    skipped.append(name)
                else:
                    files[f"{name}.sql"] = body(table)
            write(os.path.join(home, "unity-catalog", schema), files)
        except (ReadError, KeyError, OSError) as e:
            # What was copied before stays.
            print(f"{e if isinstance(e, ReadError) else f'{schema}: {e!r}'}", file=sys.stderr)
            failed = True
            continue
        print(f"{schema}: {len(files)} definitions copied")
        if hidden:
            print(f"  no text for {', '.join(map(ascii, sorted(hidden)))}: Unity Catalog may show a view's text only to its owner")
        if skipped:
            print(f"  not copied, for their names: {', '.join(map(ascii, sorted(skipped)))}")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
