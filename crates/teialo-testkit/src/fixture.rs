use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use teialo_store::MemoryStore;
use teialo_workspace::{SyncOptions, SyncOutcome, Workspace};
use tempfile::TempDir;

/// Repository root (the directory with `packs/` and `fixtures/`).
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repository root")
}

/// The `ods` executable for fixtures that use OpenDataSuite: `TEIALO_ODS_BIN`, else `ods`.
pub fn ods_binary() -> String {
    std::env::var("TEIALO_ODS_BIN").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "ods".into())
}

/// Whether OpenDataSuite can be run, so tests that need it can skip clearly.
pub fn ods_available() -> bool {
    Command::new(ods_binary()).arg("--version").output().is_ok_and(|o| o.status.success())
}

/// Why a fixture cannot be used yet: one built from a project outside this
/// repository (it has a `build.sh`) whose dbt manifest has not been built.
pub fn fixture_not_built(name: &str) -> Option<String> {
    let dir = repo_root().join("fixtures").join(name);
    (dir.join("build.sh").exists() && !dir.join("target/manifest.json").exists())
        .then(|| format!("fixture `{name}` is not built: run fixtures/{name}/build.sh"))
}

/// Where a fixture keeps its records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// In this process, shared by every store the fixture's workspaces open.
    Memory,
    /// In `.teialo/store.db`, where other processes (`teialo mcp`) see them too.
    Sqlite,
}

impl Backend {
    /// `TEIALO_TEST_STORE` (`memory` or `sqlite`), by default memory. CI runs
    /// the tests once with each.
    pub fn from_env() -> Result<Self> {
        match std::env::var("TEIALO_TEST_STORE").unwrap_or_default().as_str() {
            "" | "memory" => Ok(Self::Memory),
            "sqlite" => Ok(Self::Sqlite),
            other => bail!("TEIALO_TEST_STORE is `{other}`: use memory or sqlite"),
        }
    }
}

/// A disposable copy of a fixture workspace whose central source is a local
/// git repository built from `packs/`, synced and locked.
pub struct Fixture {
    _dir: TempDir,
    pub root: PathBuf,
    pub central: PathBuf,
    pub(crate) memory: Option<MemoryStore>,
}

fn git(dir: &Path, args: &[&str]) -> Result<()> {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=teialo-testkit", "-c", "user.email=testkit@example.invalid", "-c", "init.defaultBranch=main"])
        .args(args)
        .status()
        .context("running git")?;
    if !status.success() {
        bail!("git {} failed", args.join(" "));
    }
    Ok(())
}

pub(crate) fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Load the workspace at `root`, keeping its records in `memory` if given.
pub(crate) fn load(root: &Path, memory: Option<MemoryStore>) -> Result<Workspace> {
    let workspace = Workspace::load(root)?;
    Ok(match memory {
        Some(memory) => workspace.with_store_opener(move || Ok(Box::new(memory.clone()))),
        None => workspace,
    })
}

impl Fixture {
    /// Copy `fixtures/<name>` and sync it.
    pub fn new(name: &str) -> Result<Self> {
        Self::with_overlay(name, None)
    }

    /// Copy `fixtures/<name>`, copy `overlay`'s files over it (a variant of
    /// the fixture, e.g. one fact changed), and sync it.
    pub fn with_overlay(name: &str, overlay: Option<&Path>) -> Result<Self> {
        Self::with_backend(name, overlay, Backend::from_env()?)
    }

    /// [`Fixture::with_overlay`], keeping the records in `backend`.
    pub fn with_backend(name: &str, overlay: Option<&Path>, backend: Backend) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let central = dir.path().join("central");
        copy_dir(&repo_root().join("packs"), &central.join("packs"))?;
        git(&central, &["init", "-q"])?;
        git(&central, &["add", "."])?;
        git(&central, &["commit", "-q", "-m", "central pack"])?;

        let root = dir.path().join("workspace");
        copy_dir(&repo_root().join("fixtures").join(name), &root)?;
        if let Some(overlay) = overlay {
            if !overlay.is_dir() {
                bail!("fixture overlay {} is not a directory", overlay.display());
            }
            copy_dir(overlay, &root)?;
        }
        let config = root.join("teialo.toml");
        let text = std::fs::read_to_string(&config)?
            .replace("REPLACED_BY_TESTKIT", &central.to_string_lossy())
            .replace("\"ODS_SOURCE\"", &serde_json::to_string(&repo_root().join("examples/opendatasuite/ods_source.py"))?)
            .replace("\"ODS_BIN\"", &serde_json::to_string(&ods_binary())?);
        std::fs::write(&config, text)?;

        let fixture = Self { _dir: dir, root, central, memory: (backend == Backend::Memory).then(MemoryStore::new) };
        let workspace = fixture.workspace()?;
        // Fixture commands are part of this repository; trust them as a person would.
        for source in &workspace.config.sources {
            workspace.trust(&source.id)?;
        }
        let mut store = workspace.open_store()?;
        for report in workspace.sync(&mut store, &SyncOptions::default())? {
            if let SyncOutcome::Failed { error, .. } = report.outcome {
                bail!("fixture source {} failed to sync: {error}", report.source_id);
            }
        }
        Ok(fixture)
    }

    /// Load the workspace, with its store in the fixture's backend.
    pub fn workspace(&self) -> Result<Workspace> {
        load(&self.root, self.memory.clone())
    }

    /// Contents of every repository file outside the machine-local state directory.
    pub fn repository_files(&self) -> Result<BTreeMap<String, String>> {
        let mut files = BTreeMap::new();
        collect(&self.root, &self.root, &mut files)?;
        Ok(files)
    }
}

fn collect(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let rel = path.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
        if rel == teialo_workspace::workspace::STATE_DIR {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, out)?;
        } else {
            out.insert(rel, std::fs::read_to_string(&path).unwrap_or_else(|_| "<binary>".into()));
        }
    }
    Ok(())
}
