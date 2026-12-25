# Unity Catalog definitions, for an agent to read

Some of what a team knows is only in the catalog: a view written in a SQL
editor, a metric view with its measures. `definitions.py` copies those
definitions to your machine, so an agent can read them as it reads files
(skill `derive-facts`) and a fact can point at the lines it came from.

```sh
databricks auth login --host https://<your-workspace> --profile <profile>
python3 definitions.py --profile <profile> main.sales main.finance
```

- It runs `databricks tables list` as you: it copies what you may see, no more.
- It copies views, metric views, materialized views and streaming tables: their
  text and comments. It never reads rows.
- The copies go to `.teialo/definitions/unity-catalog/`, which is never
  committed. A colleague without your access does not get them; `teialo check`
  tells them it could not check those facts.
- Unity Catalog may give a view's text only to its owner. Those without text are
  listed, not left out silently.
- Run it again to refresh. If a schema cannot be read, the last copy stays.

Then ask your agent, for example: “Derive facts from
`.teialo/definitions/unity-catalog/main.sales`.” After a refresh, `teialo check`
shows the facts whose definition changed.

Tested against recorded answers of the Databricks CLI, not yet against a live
workspace.
