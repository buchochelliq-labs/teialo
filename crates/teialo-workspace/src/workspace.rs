use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use teialo_core::{Layer, Page, Record, ResolutionMode, Resolver, Schema, Source, SourceError, SourceInfo, vocab};
use teialo_store::{SourceState, Store, StoreError};

use crate::config::{CONFIG_FILE, Config, ResolutionConfig, SourceConfig};
use crate::kinds::{ConfiguredSource, SourceContext, SourceKinds, SourceRole};
use crate::local::{LocalConfig, Trust, TrustedCommand};
use crate::lock::{Lock, LockedSource};

/// Directory, relative to the workspace root, for machine-local state.
pub const STATE_DIR: &str = ".teialo";
const MAX_PAGES: usize = 10_000;

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error("{0}")]
    Config(String),
    /// A source could not give its records.
    #[error(transparent)]
    Source(#[from] SourceError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl WorkspaceError {
    /// A short name for the kind of error, which stays the same when the
    /// message is reworded: `config`, `source_unavailable`, `source_denied`,
    /// `source_invalid`, `store` or `io`.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Config(_) => "config",
            Self::Source(SourceError::Unavailable { .. }) => "source_unavailable",
            Self::Source(SourceError::Denied { .. }) => "source_denied",
            Self::Source(SourceError::Invalid { .. }) => "source_invalid",
            Self::Store(_) => "store",
            Self::Io(_) => "io",
        }
    }
}

pub type Result<T> = std::result::Result<T, WorkspaceError>;

pub fn now_rfc3339() -> String {
    time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339).expect("formattable time")
}

pub struct Workspace {
    /// Where `teialo.toml` is. Empty for [`Workspace::hosted`], which has no files.
    pub root: PathBuf,
    /// Shared configuration with this machine's `.teialo/local.toml` applied.
    pub config: Config,
    /// Sources disabled on this machine. Their lock entries are kept.
    pub disabled: Vec<String>,
    /// The configured sources, by id.
    sources: BTreeMap<String, Box<dyn ConfiguredSource>>,
    /// Sources whose command was set in `.teialo/local.toml`.
    own_commands: Vec<String>,
    /// Opens the store; `None` for the default, a file in the state directory.
    store_opener: Option<StoreOpener>,
    /// Whether the workspace is a directory with `teialo.toml`, `teialo.lock`
    /// and `.teialo/`. A hosted one reads and writes no file.
    files: bool,
    /// The time every answer and sync takes as now: see [`Workspace::at`].
    clock: Option<String>,
    /// What words mean to a hosted workspace's team, which has no pack of its
    /// own to say it: see [`crate::meanings`].
    pub(crate) meanings: BTreeMap<String, String>,
}

/// A source a host program passes to [`Workspace::hosted`].
pub struct HostSource {
    /// The id and layer every record of the source must carry. `kind` is a
    /// name for people, shown in the status.
    pub info: SourceInfo,
    pub role: SourceRole,
    pub source: Arc<dyn Source>,
}

impl ConfiguredSource for HostSource {
    fn open(&self, _: &SourceContext) -> Result<Box<dyn Source>> {
        Ok(Box::new(Shared(self.source.clone())))
    }

    fn role(&self) -> SourceRole {
        self.role
    }
}

struct Shared(Arc<dyn Source>);

impl Source for Shared {
    fn info(&self) -> SourceInfo {
        self.0.info()
    }

    fn fetch(&self, cursor: Option<&str>) -> std::result::Result<Page, SourceError> {
        self.0.fetch(cursor)
    }
}

/// Opens a workspace's store; see [`Workspace::with_store_opener`].
type StoreOpener = Arc<dyn Fn() -> std::result::Result<Box<dyn Store>, StoreError> + Send + Sync>;

#[derive(Clone, Debug, Default)]
pub struct SyncOptions {
    /// Use `teialo.lock` commits and fail if a git source is not locked (CI mode).
    pub locked: bool,
    /// Only sync these sources; all others keep their current generation.
    pub only: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum SyncOutcome {
    Synced {
        version: Option<String>,
        records: usize,
        /// What the source says the person syncing should know.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        notes: Vec<String>,
    },
    /// The previous generation is kept (stale-on-error).
    Failed {
        error: String,
        /// [`WorkspaceError::code`] of the error.
        code: String,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct SyncReport {
    pub source_id: String,
    #[serde(flatten)]
    pub outcome: SyncOutcome,
}

impl Workspace {
    /// Load `root`'s `teialo.toml`, with the built-in source kinds.
    pub fn load(root: impl Into<PathBuf>) -> Result<Self> {
        Self::load_with(root, &SourceKinds::default())
    }

    /// [`Workspace::load`], with the source kinds in `kinds`.
    pub fn load_with(root: impl Into<PathBuf>, kinds: &SourceKinds) -> Result<Self> {
        let root = root.into();
        let path = root.join(CONFIG_FILE);
        let text = std::fs::read_to_string(&path).map_err(|e| WorkspaceError::Config(format!("cannot read {}: {e}", path.display())))?;
        let mut config: Config = toml::from_str(&text).map_err(|e| WorkspaceError::Config(format!("{}: {e}", path.display())))?;
        validate(&config)?;
        let applied = LocalConfig::read(&root)?.apply(&mut config, kinds)?;
        validate(&config)?;
        // After local.toml: a source of a kind this machine lacks can be disabled.
        let mut sources = BTreeMap::new();
        for source in &config.sources {
            let invalid = |e: String| WorkspaceError::Config(format!("{}: source `{}`: {e}", path.display(), source.id));
            let kind = kinds.get(&source.kind).map_err(|e| invalid(e.to_string()))?;
            sources.insert(source.id.clone(), kind.configure(&source.settings).map_err(invalid)?);
        }
        check_teams(&sources)?;
        Ok(Self {
            root,
            config,
            disabled: applied.disabled,
            sources,
            own_commands: applied.own_commands,
            store_opener: None,
            files: true,
            clock: None,
            meanings: BTreeMap::new(),
        })
    }

    /// A workspace a host program assembles from its own sources, with no
    /// `teialo.toml`. It reads and writes no file, runs nothing and opens no
    /// connection; what a source does when it is fetched is the host's.
    /// Records go where the host says: see [`crate::Graph`].
    pub fn hosted(resolution: ResolutionConfig, sources: Vec<HostSource>) -> Result<Self> {
        let config = Config {
            resolution,
            sources: sources
                .iter()
                .map(|s| SourceConfig { id: s.info.id.clone(), layer: s.info.layer, kind: s.info.kind.clone(), settings: toml::Table::new() })
                .collect(),
            ..Config::default()
        };
        validate(&config)?;
        let sources: BTreeMap<_, _> = sources.into_iter().map(|s| (s.info.id.clone(), Box::new(s) as Box<dyn ConfiguredSource>)).collect();
        check_teams(&sources)?;
        Ok(Self {
            root: PathBuf::new(),
            config,
            disabled: Vec::new(),
            sources,
            own_commands: Vec::new(),
            store_opener: None,
            files: false,
            clock: None,
            meanings: BTreeMap::new(),
        })
    }

    /// Answer and sync as if it were `time` (RFC 3339): what holds, what has
    /// ended, and the time a sync records. For tests, whose answers are then
    /// the same on every run.
    pub fn at(mut self, time: impl Into<String>) -> Self {
        self.clock = Some(time.into());
        self
    }

    /// The time taken as now: the clock's, unless [`Workspace::at`] set one.
    pub fn now(&self) -> String {
        self.clock.clone().unwrap_or_else(now_rfc3339)
    }

    pub fn state_dir(&self) -> PathBuf {
        self.root.join(STATE_DIR)
    }

    /// Keep records in another backend. `open` is called for every
    /// [`Workspace::open_store`], and each store it returns must hold the same
    /// records, e.g. clones of one [`teialo_store::MemoryStore`].
    pub fn with_store_opener(mut self, open: impl Fn() -> std::result::Result<Box<dyn Store>, StoreError> + Send + Sync + 'static) -> Self {
        self.store_opener = Some(Arc::new(open));
        self
    }

    /// The workspace's store: by default SQLite, in `.teialo/store.db`.
    pub fn open_store(&self) -> Result<Box<dyn Store>> {
        match &self.store_opener {
            Some(open) => Ok(open()?),
            None if !self.files => Err(WorkspaceError::Config("a hosted workspace has no store of its own".into())),
            None => self.open_default_store(),
        }
    }

    #[cfg(feature = "sqlite")]
    fn open_default_store(&self) -> Result<Box<dyn Store>> {
        std::fs::create_dir_all(self.state_dir())?;
        Ok(Box::new(teialo_store::SqliteStore::open(&self.state_dir().join("store.db"))?))
    }

    #[cfg(not(feature = "sqlite"))]
    fn open_default_store(&self) -> Result<Box<dyn Store>> {
        Err(WorkspaceError::Config("built without the `sqlite` feature: give the workspace a store with `with_store_opener`".into()))
    }

    pub fn source_config(&self, id: &str) -> Option<&SourceConfig> {
        self.config.sources.iter().find(|s| s.id == id)
    }

    pub fn resolver(&self, as_of: Option<String>) -> Resolver {
        Resolver { priority: self.config.resolution.priority.clone(), mode: self.config.resolution.mode, as_of }
    }

    pub fn resolution_mode(&self) -> ResolutionMode {
        self.config.resolution.mode
    }

    pub fn schema(&self, store: &dyn Store) -> Result<Schema> {
        let records: Vec<Record> = store.records_with_predicate(vocab::CARDINALITY)?;
        Ok(Schema::resolve(&records, &self.resolver(None)))
    }

    /// What `id`'s facts are to readers; `None` if it is not configured.
    pub fn source_role(&self, id: &str) -> Option<SourceRole> {
        self.sources.get(id).map(|s| s.role())
    }

    /// Ids of the configured sources with `role`.
    pub fn sources_with_role(&self, role: SourceRole) -> BTreeSet<String> {
        self.sources.iter().filter(|(_, s)| s.role() == role).map(|(id, _)| id.clone()).collect()
    }

    /// Whether each person syncs `id` with their own access.
    pub fn synced_with_own_access(&self, id: &str) -> bool {
        self.sources.get(id).is_none_or(|s| s.own_access())
    }

    /// A path from `teialo.toml`: see [`SourceContext::resolve_path`].
    pub fn resolve_path(&self, path: &str) -> PathBuf {
        match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
            (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
            _ => self.root.join(path),
        }
    }

    fn configured(&self, id: &str) -> Result<&dyn ConfiguredSource> {
        self.sources.get(id).map(|s| &**s).ok_or_else(|| WorkspaceError::Config(format!("unknown source `{id}`")))
    }

    /// Directory of a local pack source.
    pub fn pack_dir(&self, source: &SourceConfig) -> Option<PathBuf> {
        Some(self.root.join(self.sources.get(&source.id)?.pack_dir()?))
    }

    /// The command a source would run that needs this person's trust, if any.
    /// Commands set in `.teialo/local.toml` need none.
    pub fn command_needing_trust(&self, source: &SourceConfig) -> Option<Vec<String>> {
        if self.own_commands.contains(&source.id) {
            return None;
        }
        self.sources.get(&source.id)?.command()
    }

    /// Record that this person allows `source_id` to run its current command.
    pub fn trust(&self, source_id: &str) -> Result<Option<Vec<String>>> {
        let source = self.source_config(source_id).ok_or_else(|| WorkspaceError::Config(format!("unknown source `{source_id}`")))?;
        let Some(command) = self.command_needing_trust(source) else {
            return Ok(None);
        };
        let mut trust = Trust::read(&self.root)?;
        trust.entries.retain(|t| t.source != source_id);
        trust.entries.push(TrustedCommand { source: source_id.to_string(), command: command.clone(), trusted_at: now_rfc3339() });
        trust.write(&self.root)?;
        Ok(Some(command))
    }

    fn check_trust(&self, source: &SourceConfig) -> Result<()> {
        if let Some(command) = self.command_needing_trust(source)
            && !Trust::read(&self.root)?.allows(&source.id, &command)
        {
            return Err(WorkspaceError::Config(format!(
                "source `{}` would run {:?} from teialo.toml, which this machine has not trusted (or it changed since). Review it, then run `teialo trust {}`",
                source.id, command, source.id
            )));
        }
        Ok(())
    }

    /// Sync configured sources into `store`. A failing source keeps its previous
    /// generation and is reported; other sources continue.
    pub fn sync(&self, store: &mut dyn Store, options: &SyncOptions) -> Result<Vec<SyncReport>> {
        let lock = if self.files { Lock::read(&self.root)? } else { None };
        let mut new_lock = Lock { version: 1, sources: Vec::new() };
        let mut reports = Vec::new();

        // Background goes last: its links are matched against what the other
        // sources hold after this sync.
        let (background, mut order): (Vec<&SourceConfig>, Vec<&SourceConfig>) =
            self.config.sources.iter().partition(|s| self.source_role(&s.id) == Some(SourceRole::Background));
        // What reads the packs' mappings goes after the packs, and what looks up
        // tables and terms after those that describe them.
        order.sort_by_key(|s| self.sources.get(&s.id).map(|c| (c.after_sources(), c.after_vocabulary())));
        order.extend(background);
        for source in order {
            let url = self.configured(&source.id)?.lock_url();
            // Its pin so far, unless it was for another address.
            let previous = url.and_then(|url| lock.as_ref()?.get(&source.id, url));
            let selected = options.only.as_ref().is_none_or(|only| only.contains(&source.id));
            if !selected {
                new_lock.sources.extend(previous.cloned());
                continue;
            }
            let outcome = match self.sync_one(store, source, previous, options.locked) {
                Ok((version, records, notes)) => {
                    if let (Some(url), Some(commit)) = (url, &version) {
                        new_lock.sources.push(LockedSource { id: source.id.clone(), url: url.to_string(), commit: commit.clone() });
                    }
                    SyncOutcome::Synced { version, records, notes }
                }
                Err(error) => {
                    new_lock.sources.extend(previous.cloned());
                    SyncOutcome::Failed { error: error.to_string(), code: error.code().to_string() }
                }
            };
            reports.push(SyncReport { source_id: source.id.clone(), outcome });
        }

        let position = |id: &str| self.config.sources.iter().position(|s| s.id == id);
        reports.sort_by_key(|r| position(&r.source_id));
        new_lock.sources.sort_by_key(|s| position(&s.id));

        // A source disabled on this machine keeps its pin for everyone else.
        if let Some(lock) = &lock {
            for previous in lock.sources.iter().filter(|s| self.disabled.contains(&s.id)) {
                new_lock.sources.push(previous.clone());
            }
        }

        for stale in store.sources()? {
            if self.source_config(&stale.source_id).is_none() {
                store.remove_source(&stale.source_id)?;
            }
        }
        if self.files && !options.locked && lock.as_ref() != Some(&new_lock) && (!new_lock.sources.is_empty() || lock.is_some()) {
            new_lock.write(&self.root)?;
        }
        Ok(reports)
    }

    fn sync_one(&self, store: &mut dyn Store, config: &SourceConfig, pin: Option<&LockedSource>, locked: bool) -> Result<(Option<String>, usize, Vec<String>)> {
        self.check_trust(config)?;
        let configured = self.configured(&config.id)?;
        if locked && configured.lock_url().is_some() && pin.is_none() {
            return Err(WorkspaceError::Config(format!("source `{}` is not in teialo.lock; run `teialo sync` without --locked", config.id)));
        }
        let source = configured.open(&SourceContext {
            info: SourceInfo { id: config.id.clone(), kind: config.kind.clone(), layer: config.layer },
            root: &self.root,
            workspace: self,
            store,
            background: &self.sources_with_role(SourceRole::Background),
            pinned: pin.filter(|_| locked).map(|p| p.commit.clone()),
        })?;
        self.fetch(store, config, &*source)
    }

    /// Replace what `store` has of one source with what `source` gives now.
    pub(crate) fn fetch(&self, store: &mut dyn Store, config: &SourceConfig, source: &dyn Source) -> Result<(Option<String>, usize, Vec<String>)> {
        let retrieved_at = self.now();
        let (mut records, mut notes) = (Vec::new(), Vec::new());
        let mut cursor: Option<String> = None;
        let (mut version, mut as_of) = (None, None);
        for _ in 0..MAX_PAGES {
            let page = source.fetch(cursor.as_deref())?;
            version = page.version.or(version);
            as_of = page.as_of.or(as_of);
            notes.extend(page.notes);
            for mut record in page.records {
                if record.provenance.source_id != config.id || record.provenance.layer != config.layer {
                    return Err(WorkspaceError::Config(format!("source `{}` returned a record attributed to `{}`", config.id, record.provenance.source_id)));
                }
                record.claim.valid.check().map_err(|e| SourceError::Invalid {
                    source_id: config.id.clone(),
                    message: format!("`{} {}`: {e}", record.claim.subject, record.claim.predicate),
                })?;
                record.provenance.retrieved_at.get_or_insert_with(|| retrieved_at.clone());
                if record.provenance.source_version.is_none() {
                    record.provenance.source_version = version.clone();
                }
                records.push(record);
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => {
                    let state = SourceState {
                        source_id: config.id.clone(),
                        kind: config.kind.clone(),
                        layer: config.layer,
                        version: version.clone(),
                        synced_at: as_of.unwrap_or(retrieved_at),
                        record_count: records.len(),
                    };
                    store.replace_source(&state, &records)?;
                    return Ok((version, records.len(), notes));
                }
            }
        }
        Err(WorkspaceError::Config(format!("source `{}` exceeded {MAX_PAGES} pages", config.id)))
    }

    /// The pack that receives accepted proposals.
    pub fn proposal_target(&self) -> Result<(&SourceConfig, PathBuf)> {
        let source = match &self.config.proposals.target {
            Some(id) => self.source_config(id).ok_or_else(|| WorkspaceError::Config(format!("proposal target `{id}` is not a configured source")))?,
            None => self
                .config
                .sources
                .iter()
                .find(|s| s.layer == Layer::Repository && self.pack_dir(s).is_some())
                .ok_or_else(|| WorkspaceError::Config("no repository-layer pack source to receive proposals".into()))?,
        };
        let dir = self.pack_dir(source).ok_or_else(|| WorkspaceError::Config(format!("proposal target `{}` must be a pack source", source.id)))?;
        Ok((source, dir))
    }
}

/// `team/source` names another team's source, and nothing else does: that is
/// how its facts are told from the team's own.
fn check_teams(sources: &BTreeMap<String, Box<dyn ConfiguredSource>>) -> Result<()> {
    for (id, source) in sources {
        match (source.role() == SourceRole::Borrowed, crate::sharing::is_borrowed(id)) {
            (true, false) => return Err(WorkspaceError::Config(format!("source `{id}` is borrowed, so its id must name the team too: `team/{id}`"))),
            (false, true) => return Err(WorkspaceError::Config(format!("source id `{id}`: only a borrowed source has a `/` in its id"))),
            _ => {}
        }
    }
    Ok(())
}

/// Source ids are usable and unique, and priorities name them.
pub(crate) fn validate(config: &Config) -> Result<()> {
    let mut seen = BTreeSet::new();
    for source in &config.sources {
        // One `/` at most, between a team and its source.
        let (team, own) = source.id.split_once('/').unwrap_or(("-", &source.id));
        if team.is_empty() || own.is_empty() || !team.chars().chain(own.chars()).all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err(WorkspaceError::Config(format!("source id `{}` must be non-empty ASCII letters, digits, - or _", source.id)));
        }
        if !seen.insert(&source.id) {
            return Err(WorkspaceError::Config(format!("duplicate source id `{}`", source.id)));
        }
    }
    if let Some(base) = &config.export.base {
        crate::export::check_base(base).map_err(WorkspaceError::Config)?;
    }
    if let Some(license) = config.export.license.as_ref().filter(|l| !crate::export::is_web_address(l)) {
        return Err(WorkspaceError::Config(format!(
            "the export's license is `{license}`; it must be the address of a licence, such as `https://creativecommons.org/licenses/by/4.0/`"
        )));
    }
    for id in &config.resolution.priority {
        if !seen.contains(id) {
            return Err(WorkspaceError::Config(format!("resolution priority names unknown source `{id}`")));
        }
    }
    Ok(())
}

/// Convenience for tests and tools: does `root` contain an `teialo.toml`?
pub fn is_workspace(root: &Path) -> bool {
    root.join(CONFIG_FILE).is_file()
}
