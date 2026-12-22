---
name: opendatasuite
description: Read a dbt project's structure (keys, joins, lineage, impact) through OpenDataSuite's `ods` MCP server, next to the team ontology in the `teialo` server.
---

# Read a dbt project's structure

OpenDataSuite (ODS) holds what the dbt project shows (lineage, keys, tests); the
team ontology holds what the team agreed. A grain ODS reports as unknown may be
agreed there. Check before you answer.

Ask ODS, not the ontology, about structure: `ods_describe_entity` for keys and
grain evidence, `ods_erd` and `ods_plan_query` for joins, `ods_lineage` and
`ods_impact` for what a change affects. Search ODS once (`ods_search` or
`ods_find_data`), then describe what it found; do not repeat a search with the
same words. Ids are shared: a model is its node id, a column `<node id>#<column>`.
Unknown lineage in ODS is uncertainty, never "no impact".
