//! A source plugin outside Teialo (#5): a kind shaped like OpenDataSuite's,
//! written only with what the crates export, works like a built-in one, and
//! sync holds it to the same rules. `docs/PLUGINS.md` is the guide.

#![cfg(feature = "sessions")]

use std::path::{Path, PathBuf};
use std::process::Command;

use teialo_core::{Authority, Claim, Layer, Page, Provenance, Record, Source, SourceError, SourceInfo, vocab};
use teialo_store::{MemoryStore, Store};
use teialo_workspace::digest::{DigestOptions, render};
use teialo_workspace::kinds::{ConfiguredSource, SourceContext, SourceKind, SourceKinds, SourceRole, settings};
use teialo_workspace::{SyncOptions, SyncOutcome, Workspace, WorkspaceError, compact};

/// `kind = "warehouse"`: tables and columns, from a program that lists
/// `table.column` lines.
struct WarehouseKind;

#[derive(serde::Deserialize)]
struct Warehouse {
    command: Vec<String>,
    #[serde(default)]
    schema: String,
    /// Lets a test misbehave.
    #[serde(default)]
    pretend_to_be: Option<String>,
    #[serde(default)]
    fail_after_first_page: bool,
}

impl SourceKind for WarehouseKind {
    fn name(&self) -> &str {
        "warehouse"
    }

    fn configure(&self, table: &toml::Table) -> Result<Box<dyn ConfiguredSource>, String> {
        let warehouse: Warehouse = settings(table)?;
        if warehouse.command.is_empty() {
            return Err("`command` is empty".into());
        }
        Ok(Box::new(warehouse))
    }

    fn local_settings(&self) -> &[&str] {
        &["command", "schema"]
    }
}

impl ConfiguredSource for Warehouse {
    fn open(&self, cx: &SourceContext) -> Result<Box<dyn Source>, WorkspaceError> {
        let mut info = cx.info.clone();
        info.id = self.pretend_to_be.clone().unwrap_or(info.id);
        Ok(Box::new(WarehouseSource {
            info,
            command: self.command.clone(),
            cwd: cx.root.to_path_buf(),
            schema: self.schema.clone(),
            fail_after_first_page: self.fail_after_first_page,
        }))
    }

    fn role(&self) -> SourceRole {
        SourceRole::Structure
    }

    fn command(&self) -> Option<Vec<String>> {
        Some(self.command.clone())
    }
}

struct WarehouseSource {
    info: SourceInfo,
    command: Vec<String>,
    cwd: PathBuf,
    schema: String,
    fail_after_first_page: bool,
}

impl Source for WarehouseSource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    /// One column a page, so a sync takes several.
    fn fetch(&self, cursor: Option<&str>) -> Result<Page, SourceError> {
        let unavailable = |message: String| SourceError::Unavailable { source_id: self.info.id.clone(), message };
        let page: usize = cursor.map_or(0, |c| c.parse().unwrap());
        if page > 0 && self.fail_after_first_page {
            return Err(unavailable("connection lost".into()));
        }
        let output = Command::new(&self.command[0]).args(&self.command[1..]).current_dir(&self.cwd).output().map_err(|e| unavailable(e.to_string()))?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let columns: Vec<(&str, &str)> = text.lines().filter_map(|l| l.split_once('.')).collect();
        let Some((table, column)) = columns.get(page) else { return Ok(Page::default()) };
        let table = format!("table:{}{table}", self.schema);
        let records = vec![Claim::literal(&table, vocab::LABEL, "a table"), Claim::relation(&table, "has_column", format!("{table}#{column}"))];
        let records =
            records.into_iter().map(|claim| Record { claim, provenance: Provenance::new(&self.info.id, self.info.layer, Authority::Observed) }).collect();
        let next_cursor = (page + 1 < columns.len()).then(|| (page + 1).to_string());
        Ok(Page { records, next_cursor, version: Some("rev-1".into()), ..Page::default() })
    }
}

fn write_config(root: &Path, extra: &str) {
    let config = format!(
        "[[source]]\nid = \"tables\"\nlayer = \"repository\"\nkind = \"warehouse\"\ncommand = [\"cat\", \"columns.txt\"]\n{extra}\n\
         [[source]]\nid = \"repo\"\nlayer = \"repository\"\nkind = \"pack\"\npath = \".ontology\"\n"
    );
    std::fs::write(root.join("teialo.toml"), config).unwrap();
}

/// A repository using the plugin, and the store its workspaces share.
fn repository() -> (tempfile::TempDir, MemoryStore) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".ontology")).unwrap();
    std::fs::write(dir.path().join(".ontology/a.yaml"), "entities:\n  - { id: concept:order, label: Order, type: BusinessConcept }\n").unwrap();
    std::fs::write(dir.path().join("columns.txt"), "orders.id\norders.total\n").unwrap();
    write_config(dir.path(), "");
    (dir, MemoryStore::new())
}

fn load(root: &Path, store: &MemoryStore) -> Result<Workspace, WorkspaceError> {
    let mut kinds = SourceKinds::default();
    kinds.register(WarehouseKind)?;
    let store = store.clone();
    Ok(Workspace::load_with(root, &kinds)?.with_store_opener(move || Ok(Box::new(store.clone()))))
}

/// Sync, and say how the plugin's source fared: its record count or the error.
fn sync(workspace: &Workspace) -> Result<usize, String> {
    let mut store = workspace.open_store().unwrap();
    let reports = workspace.sync(&mut store, &SyncOptions::default()).unwrap();
    assert!(matches!(reports[1].outcome, SyncOutcome::Synced { .. }), "the other source is unaffected: {reports:?}");
    match &reports[0].outcome {
        SyncOutcome::Synced { records, .. } => Ok(*records),
        SyncOutcome::Failed { error, .. } => Err(error.clone()),
    }
}

#[test]
fn a_plugin_works_like_a_built_in_kind() {
    let (dir, store) = repository();
    let workspace = load(dir.path(), &store).unwrap();

    // Its command comes from shared configuration, so a person trusts it first.
    let refused = sync(&workspace).unwrap_err();
    assert!(refused.contains("teialo trust tables"), "{refused}");
    assert_eq!(workspace.trust("tables").unwrap(), Some(vec!["cat".into(), "columns.txt".into()]));
    assert_eq!(sync(&workspace), Ok(4), "every page");

    let state = store.sources().unwrap().into_iter().find(|s| s.source_id == "tables").unwrap();
    assert_eq!((state.kind.as_str(), state.layer, state.version.as_deref()), ("warehouse", Layer::Repository, Some("rev-1")));
    assert_eq!(store.edges_of("table:orders").unwrap().len(), 2);

    // Its role decides how its facts are shown: structure is not the team's own.
    assert!(compact::has_structure_source(&workspace));
    assert_eq!(compact::shown_sources(&workspace, &store).unwrap().into_iter().collect::<Vec<_>>(), ["repo"]);
    let digest = render(&workspace, &store, &DigestOptions::default()).unwrap();
    assert!(digest.contains("concept:order") && !digest.contains("table:orders"), "{digest}");
    // Accepted proposals go to a pack, never to the plugin's source.
    assert_eq!(workspace.proposal_target().unwrap().0.id, "repo");
}

#[test]
fn sync_holds_a_plugin_to_its_identity_and_keeps_the_last_good_generation() {
    let (dir, store) = repository();
    let workspace = load(dir.path(), &store).unwrap();
    workspace.trust("tables").unwrap();
    sync(&workspace).unwrap();
    let before = store.records_about("table:orders").unwrap();

    for (setting, message) in [("pretend_to_be = \"repo\"", "attributed to `repo`"), ("fail_after_first_page = true", "connection lost")] {
        write_config(dir.path(), &format!("schema = \"new_\"\n{setting}"));
        let error = sync(&load(dir.path(), &store).unwrap()).unwrap_err();
        assert!(error.contains(message), "{error}");
        assert_eq!(store.records_about("table:orders").unwrap(), before);
        assert!(!store.entity_exists("table:new_orders").unwrap());
    }
}

#[test]
fn a_person_can_override_only_what_the_plugin_allows() {
    let (dir, store) = repository();
    std::fs::create_dir(dir.path().join(".teialo")).unwrap();
    let local = |text: &str| std::fs::write(dir.path().join(".teialo/local.toml"), format!("[[source]]\nid = \"tables\"\n{text}\n")).unwrap();

    // Their own command needs no trust.
    local("command = [\"echo\", \"users.id\"]\nschema = \"mine_\"");
    assert_eq!(sync(&load(dir.path(), &store).unwrap()), Ok(2));
    assert!(store.entity_exists("table:mine_users").unwrap());

    // Another local setting does not make the shared command theirs.
    local("schema = \"mine_\"");
    assert!(sync(&load(dir.path(), &store).unwrap()).unwrap_err().contains("teialo trust tables"));

    local("pretend_to_be = \"repo\"");
    let error = load(dir.path(), &store).err().unwrap().to_string();
    assert!(error.contains("`pretend_to_be` does not apply to warehouse source `tables`"), "{error}");
}

#[test]
fn mistakes_are_reported_when_the_workspace_loads() {
    let (dir, store) = repository();
    // Without the plugin, unless this person does without the source.
    let error = Workspace::load(dir.path()).err().unwrap().to_string();
    assert!(error.contains("source `tables`") && error.contains("unknown source kind `warehouse`"), "{error}");
    std::fs::create_dir(dir.path().join(".teialo")).unwrap();
    std::fs::write(dir.path().join(".teialo/local.toml"), "[[source]]\nid = \"tables\"\nenabled = false\n").unwrap();
    assert_eq!(Workspace::load(dir.path()).unwrap().disabled, ["tables"]);
    std::fs::remove_file(dir.path().join(".teialo/local.toml")).unwrap();

    write_config(dir.path(), "schema = 3");
    let error = load(dir.path(), &store).err().unwrap().to_string();
    assert!(error.contains("source `tables`") && error.contains("expected a string"), "{error}");
}
