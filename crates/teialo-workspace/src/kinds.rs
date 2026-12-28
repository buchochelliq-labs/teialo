//! Source kinds: what `kind = "…"` in `teialo.toml` can name.
//!
//! A [`SourceKind`] turns a `[[source]]` table into a [`ConfiguredSource`],
//! which opens a [`Source`] at every sync. [`SourceKinds`] holds the kinds a
//! workspace knows: `pack`, `git`, `wiki`, `command`, `borrowed`, `export`,
//! `sssom` and `odcs` by default, `skos` and `dcat` with the features of those names, and any a host
//! registers. `docs/PLUGINS.md` is the guide for authors.
//!
//! Sync, not the kind, keeps these guarantees for every source:
//!
//! - Its id and layer come from `teialo.toml`. A record attributed to another
//!   source or layer fails the sync.
//! - Its records are replaced all at once, after the last page. When anything
//!   fails, the previous generation stays.
//! - A command it says it runs ([`ConfiguredSource::command`]) needs this
//!   person's trust before the source is opened.
//!
//! ```
//! use teialo_core::{Authority, Claim, Page, Provenance, Record, Source, SourceError, SourceInfo, vocab};
//! use teialo_workspace::kinds::{ConfiguredSource, SourceContext, SourceKind, SourceKinds, settings};
//! use teialo_workspace::{Workspace, WorkspaceError};
//!
//! /// `kind = "glossary"`: a file with one `id = label` per line.
//! struct GlossaryKind;
//!
//! #[derive(serde::Deserialize)]
//! struct Glossary {
//!     path: String,
//! }
//!
//! impl SourceKind for GlossaryKind {
//!     fn name(&self) -> &str {
//!         "glossary"
//!     }
//!     fn configure(&self, table: &toml::Table) -> Result<Box<dyn ConfiguredSource>, String> {
//!         Ok(Box::new(settings::<Glossary>(table)?))
//!     }
//! }
//!
//! impl ConfiguredSource for Glossary {
//!     fn open(&self, cx: &SourceContext) -> Result<Box<dyn Source>, WorkspaceError> {
//!         Ok(Box::new(GlossarySource { info: cx.info.clone(), file: cx.resolve_path(&self.path) }))
//!     }
//! }
//!
//! struct GlossarySource {
//!     info: SourceInfo,
//!     file: std::path::PathBuf,
//! }
//!
//! impl Source for GlossarySource {
//!     fn info(&self) -> SourceInfo {
//!         self.info.clone()
//!     }
//!     fn fetch(&self, _cursor: Option<&str>) -> Result<Page, SourceError> {
//!         let text = std::fs::read_to_string(&self.file)
//!             .map_err(|e| SourceError::Unavailable { source_id: self.info.id.clone(), message: e.to_string() })?;
//!         let records = text
//!             .lines()
//!             .filter_map(|line| line.split_once('='))
//!             .map(|(id, label)| Record {
//!                 claim: Claim::literal(id.trim(), vocab::LABEL, label.trim()),
//!                 provenance: Provenance::new(&self.info.id, self.info.layer, Authority::Declared),
//!             })
//!             .collect();
//!         Ok(Page { records, ..Page::default() })
//!     }
//! }
//!
//! # let dir = tempfile::tempdir().unwrap();
//! # let root = dir.path();
//! # std::fs::write(root.join("teialo.toml"), "[[source]]\nid = \"terms\"\nlayer = \"repository\"\nkind = \"glossary\"\npath = \"terms.txt\"\n").unwrap();
//! # std::fs::write(root.join("terms.txt"), "concept:invoice = Invoice\n").unwrap();
//! let mut kinds = SourceKinds::default();
//! kinds.register(GlossaryKind)?;
//! let workspace = Workspace::load_with(root, &kinds)?;
//! # let store = teialo_store::MemoryStore::new();
//! # let workspace = workspace.with_store_opener(move || Ok(Box::new(store.clone())));
//! let mut store = workspace.open_store()?;
//! workspace.sync(&mut store, &Default::default())?;
//! assert!(store.entity_exists("concept:invoice")?);
//! # use teialo_store::Store;
//! # Ok::<(), WorkspaceError>(())
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use teialo_core::{Authority, Source, SourceInfo};
use teialo_store::Store;

use crate::command::CommandSource;
use crate::git::GitSource;
use crate::pack::PackSource;
use crate::wiki::{LinkIndex, WikiSource};
use crate::workspace::{Result, STATE_DIR, Workspace, WorkspaceError};

/// A kind of source, named by `kind` in a `[[source]]` table.
pub trait SourceKind: Send + Sync {
    fn name(&self) -> &str;

    /// Read a source's settings: its table without `id`, `layer` and `kind`.
    /// Called when the workspace loads, so it must not touch the network or
    /// run anything. The error is shown with the source's id. [`settings`]
    /// covers the usual case.
    fn configure(&self, settings: &toml::Table) -> std::result::Result<Box<dyn ConfiguredSource>, String>;

    /// Settings a person may override in `.teialo/local.toml`. Overriding one
    /// called `command` counts as their trust in that command.
    fn local_settings(&self) -> &[&str] {
        &[]
    }
}

/// What a source's facts are to the people and agents reading them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceRole {
    /// The team's own facts.
    #[default]
    Team,
    /// Structure another tool serves in full, such as a dbt project's columns
    /// and keys. Kept out of the digest and, by default, of agents' answers.
    Structure,
    /// Prose about the facts, such as wiki articles: shown as background, not
    /// in the digest. Synced after the others, so its links can be matched
    /// against what they hold.
    Background,
    /// Another team's facts, which only a source with a `team/source` id can
    /// have: see [`crate::sharing`]. In agents' answers, with the team named,
    /// but not in the digest.
    Borrowed,
}

/// One source of `teialo.toml`, its settings read.
pub trait ConfiguredSource: Send + Sync {
    /// Get ready to fetch. Called at every sync, once a command the source runs
    /// is trusted.
    fn open(&self, cx: &SourceContext) -> Result<Box<dyn Source>>;

    fn role(&self) -> SourceRole {
        SourceRole::Team
    }

    /// The command from the settings that syncing runs, if this person has to
    /// trust it. A kind that runs a program named in `teialo.toml` must return
    /// it: cloning a repository and syncing would otherwise run what it says.
    fn command(&self) -> Option<Vec<String>> {
        None
    }

    /// Set when the source's version can be pinned in `teialo.lock`: where the
    /// versions come from. A pin for another address is ignored.
    fn lock_url(&self) -> Option<&str> {
        None
    }

    /// Whether it reads what the packs say of types and predicates, such as
    /// [`teialo_core::vocab::MAPS_TO`], and so is synced after the other team
    /// and structure sources.
    fn after_vocabulary(&self) -> bool {
        false
    }

    /// Whether it looks up what the other sources describe, and so is synced
    /// after those that read the packs' words too.
    fn after_sources(&self) -> bool {
        false
    }

    /// Whether each person syncs it with their own access, so that another may
    /// not be allowed to see all of it. It is then not published to other teams
    /// unless the person insists.
    fn own_access(&self) -> bool {
        true
    }

    /// The pack directory accepted proposals can be written to, relative to the
    /// workspace root.
    fn pack_dir(&self) -> Option<&str> {
        None
    }
}

/// What a source is given when it is opened.
pub struct SourceContext<'a> {
    /// The id, kind and layer from `teialo.toml`, which every record must carry.
    pub info: SourceInfo,
    /// The workspace root.
    pub root: &'a Path,
    /// The workspace being synced, for its settings.
    pub workspace: &'a Workspace,
    /// What the sources synced so far hold.
    pub store: &'a dyn Store,
    /// Ids of the [`SourceRole::Background`] sources.
    pub background: &'a BTreeSet<String>,
    /// The version `teialo.lock` pins, when syncing with `--locked`.
    pub pinned: Option<String>,
}

impl SourceContext<'_> {
    /// A path from `teialo.toml`: relative to the workspace root, or to the
    /// home directory with a leading `~/` (where llm-wiki keeps its hub).
    pub fn resolve_path(&self, path: &str) -> PathBuf {
        self.workspace.resolve_path(path)
    }

    /// A directory of this source's own, never committed, for clones and
    /// caches. Not created yet.
    pub fn state_dir(&self) -> PathBuf {
        self.root.join(STATE_DIR).join(&self.info.kind).join(&self.info.id)
    }
}

/// Read a source's settings into `T`.
pub fn settings<T: DeserializeOwned>(table: &toml::Table) -> std::result::Result<T, String> {
    table.clone().try_into().map_err(|e: toml::de::Error| e.message().to_string())
}

/// The source kinds a workspace knows, by name.
#[derive(Clone)]
pub struct SourceKinds {
    kinds: BTreeMap<String, Arc<dyn SourceKind>>,
}

impl Default for SourceKinds {
    /// The built-in kinds.
    fn default() -> Self {
        let mut kinds = Self::empty();
        for kind in BUILT_IN {
            kinds.kinds.insert(kind.name.into(), Arc::new(kind));
        }
        kinds.register(crate::sssom::read::SssomKind).expect("no other kind has its name");
        kinds.register(crate::odcs::read::OdcsKind).expect("no other kind has its name");
        #[cfg(feature = "skos")]
        kinds.register(crate::rdf::read::RdfKind(&crate::rdf::read::SKOS_FILE)).expect("no other kind has its name");
        #[cfg(feature = "dcat")]
        kinds.register(crate::rdf::read::RdfKind(&crate::rdf::read::DCAT_FILE)).expect("no other kind has its name");
        kinds
    }
}

impl SourceKinds {
    /// No kinds at all, for a host that allows only its own.
    pub fn empty() -> Self {
        Self { kinds: BTreeMap::new() }
    }

    /// Add a kind. A name can be registered once, so a plugin cannot replace
    /// another kind unnoticed.
    pub fn register(&mut self, kind: impl SourceKind + 'static) -> Result<()> {
        let name = kind.name().to_string();
        if self.kinds.contains_key(&name) {
            return Err(WorkspaceError::Config(format!("source kind `{name}` is already registered")));
        }
        self.kinds.insert(name, Arc::new(kind));
        Ok(())
    }

    /// The kind called `name`, or an error naming those there are.
    pub fn get(&self, name: &str) -> Result<&dyn SourceKind> {
        self.kinds.get(name).map(|k| &**k).ok_or_else(|| {
            let known: Vec<&str> = self.kinds.keys().map(String::as_str).collect();
            if (name == "skos" && !cfg!(feature = "skos")) || (name == "dcat" && !cfg!(feature = "dcat")) {
                return WorkspaceError::Config(format!("this program was built without the `{name}` feature, so it has no source kind `{name}`"));
            }
            WorkspaceError::Config(format!(
                "unknown source kind `{name}` (known: {}); for sources from elsewhere see https://github.com/buchochelliq-labs/teialo/blob/main/docs/PLUGINS.md",
                known.join(", ")
            ))
        })
    }
}

/// A kind of this crate.
#[derive(Clone, Copy)]
struct BuiltIn {
    name: &'static str,
    configure: fn(&toml::Table) -> std::result::Result<Box<dyn ConfiguredSource>, String>,
    local_settings: &'static [&'static str],
}

impl SourceKind for BuiltIn {
    fn name(&self) -> &str {
        self.name
    }

    fn configure(&self, table: &toml::Table) -> std::result::Result<Box<dyn ConfiguredSource>, String> {
        (self.configure)(table)
    }

    fn local_settings(&self) -> &[&str] {
        self.local_settings
    }
}

fn configure<T: ConfiguredSource + DeserializeOwned + 'static>(table: &toml::Table) -> std::result::Result<Box<dyn ConfiguredSource>, String> {
    Ok(Box::new(settings::<T>(table)?))
}

const BUILT_IN: [BuiltIn; 6] = [
    BuiltIn { name: "pack", configure: configure::<Pack>, local_settings: &[] },
    BuiltIn { name: "git", configure: configure::<Git>, local_settings: &[] },
    BuiltIn { name: "wiki", configure: configure::<Wiki>, local_settings: &[] },
    BuiltIn { name: "command", configure: configure::<Command>, local_settings: &["command"] },
    // Where the shared place is can differ between machines.
    BuiltIn { name: crate::sharing::KIND, configure: configure::<crate::sharing::Borrowed>, local_settings: &["path"] },
    BuiltIn { name: crate::takeout::KIND, configure: configure::<crate::takeout::Exported>, local_settings: &[] },
];

/// A pack directory, relative to the workspace root.
#[derive(Debug, Deserialize)]
struct Pack {
    path: String,
}

impl ConfiguredSource for Pack {
    fn open(&self, cx: &SourceContext) -> Result<Box<dyn Source>> {
        Ok(Box::new(PackSource::new(&cx.info.id, cx.info.layer, cx.root.join(&self.path))))
    }

    fn own_access(&self) -> bool {
        false
    }

    fn pack_dir(&self) -> Option<&str> {
        Some(&self.path)
    }
}

/// A pack inside a git repository. `teialo.lock` pins the commit.
#[derive(Debug, Deserialize)]
struct Git {
    url: String,
    #[serde(default = "default_rev")]
    rev: String,
    #[serde(default = "default_path")]
    path: String,
}

impl ConfiguredSource for Git {
    fn open(&self, cx: &SourceContext) -> Result<Box<dyn Source>> {
        Ok(Box::new(GitSource {
            id: cx.info.id.clone(),
            layer: cx.info.layer,
            url: self.url.clone(),
            rev: self.rev.clone(),
            path: self.path.clone(),
            checkout: cx.state_dir(),
            pinned: cx.pinned.clone(),
        }))
    }

    fn lock_url(&self) -> Option<&str> {
        Some(&self.url)
    }
}

/// A markdown wiki folder (an llm-wiki topic, an Obsidian vault or `docs/`),
/// relative to the workspace root. Its articles are background: see
/// [`crate::wiki`].
#[derive(Debug, Deserialize)]
struct Wiki {
    path: String,
    /// `inferred` for LLM-compiled articles (the default), `declared` for
    /// hand-written ones.
    #[serde(default = "default_wiki_authority")]
    authority: Authority,
}

impl ConfiguredSource for Wiki {
    fn open(&self, cx: &SourceContext) -> Result<Box<dyn Source>> {
        Ok(Box::new(WikiSource {
            id: cx.info.id.clone(),
            layer: cx.info.layer,
            dir: cx.resolve_path(&self.path),
            authority: self.authority,
            index: LinkIndex::from_store(cx.store, cx.background)?,
        }))
    }

    fn role(&self) -> SourceRole {
        SourceRole::Background
    }
}

/// Any provider: a command that prints JSON-lines records on stdout.
#[derive(Debug, Deserialize)]
struct Command {
    command: Vec<String>,
    #[serde(default = "default_command_authority")]
    authority: Authority,
    #[serde(default)]
    role: SourceRole,
}

impl ConfiguredSource for Command {
    fn open(&self, cx: &SourceContext) -> Result<Box<dyn Source>> {
        Ok(Box::new(CommandSource {
            id: cx.info.id.clone(),
            layer: cx.info.layer,
            command: self.command.clone(),
            cwd: cx.root.to_path_buf(),
            authority: self.authority,
        }))
    }

    fn role(&self) -> SourceRole {
        self.role
    }

    fn command(&self) -> Option<Vec<String>> {
        Some(self.command.clone())
    }
}

fn default_rev() -> String {
    "main".into()
}

fn default_path() -> String {
    ".".into()
}

fn default_wiki_authority() -> Authority {
    Authority::Inferred
}

fn default_command_authority() -> Authority {
    Authority::Observed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read<T: DeserializeOwned>(text: &str) -> std::result::Result<T, String> {
        settings(&toml::from_str(text).unwrap())
    }

    #[test]
    fn built_in_kinds_have_their_defaults() {
        let git: Git = read("url = \"https://example.com/ontology.git\"").unwrap();
        assert_eq!((git.rev.as_str(), git.path.as_str()), ("main", "."));
        let command: Command = read("command = [\"x\"]").unwrap();
        assert_eq!((command.authority, command.role), (Authority::Observed, SourceRole::Team));
        assert_eq!(read::<Command>("command = [\"x\"]\nrole = \"structure\"").unwrap().role(), SourceRole::Structure);
        assert!(read::<Command>("command = [\"x\"]\nrole = \"dbt\"").unwrap_err().contains("unknown variant `dbt`"));
        assert_eq!(read::<Wiki>("path = \"~/wiki\"").unwrap().authority, Authority::Inferred);
        assert!(read::<Pack>("").unwrap_err().contains("missing field `path`"));
    }

    #[test]
    fn a_name_is_registered_once_and_unknown_kinds_name_the_known_ones() {
        let mut kinds = SourceKinds::default();
        assert!(kinds.register(BUILT_IN[0]).unwrap_err().to_string().contains("already registered"));
        let error = kinds.get("sharepoint").err().unwrap().to_string();
        let known: Vec<&str> = kinds.kinds.keys().map(String::as_str).collect();
        assert!(BUILT_IN.iter().all(|kind| known.contains(&kind.name)));
        assert!(error.contains(&format!("`sharepoint` (known: {})", known.join(", "))), "{error}");
        assert!(SourceKinds::empty().get("pack").is_err());
    }
}
