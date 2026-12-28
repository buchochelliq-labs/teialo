//! A new workspace from what [`Takeout::write`](super::Takeout::write) wrote.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;
use teialo_core::{Claim, ClaimId, Layer, Record};
use teialo_store::{SourceState, Store};

use super::{Accepted, FORMAT, GRAPH, KIND, OwnPack, Settings, WORKSPACE, error};
use crate::config::{CONFIG_FILE, Config, ProposalConfig, SourceConfig, TeamConfig};
use crate::export::{self, count};
use crate::feedback;
use crate::kinds::SourceRole;
use crate::layouts::{self, Layout};
use crate::pack::{self, ClaimDef, PackFile, PackManifest};
use crate::workspace::{Result, STATE_DIR, SyncOutcome, Workspace, validate};

/// What [`restore`] made.
#[derive(Clone, Debug, Serialize)]
pub struct Restored {
    /// Facts by source.
    pub sources: BTreeMap<String, usize>,
    pub proposals: usize,
    /// The source new facts go to, a pack in `.ontology`.
    pub own_pack: String,
}

const OWN_DIR: &str = ".ontology";
const RESTORED_FILE: &str = "restored.yaml";

/// Make a workspace in `root` from the folder [`Takeout::write`](super::Takeout::write) made, with the
/// same answers. The team's own pack can be written to again; the other sources
/// read the export, until someone gives them their old settings.
///
/// Everything is read and checked before anything is written.
pub fn restore(from: &Path, root: &Path) -> Result<Restored> {
    let read = |name: &str| std::fs::read_to_string(from.join(name)).map_err(|e| error(format!("cannot read {}: {e}", from.join(name).display())));
    let text = read(WORKSPACE)?;
    let settings = Settings::parse(&text).map_err(|e| error(format!("{WORKSPACE}: {e}")))?;
    let graph = read(GRAPH)?;
    let held = export::read(&graph).map_err(|e| error(format!("{GRAPH}: {e}")))?;
    let config = settings.config(&held)?;
    let own = settings.own_pack.clone().unwrap_or_else(|| settings.new_pack());
    let packs = settings.pack_files(&held);
    let toml = config_text(&config)?;

    for taken in [CONFIG_FILE, OWN_DIR, STATE_DIR] {
        if root.join(taken).exists() {
            return Err(error(format!("{} is there already: restore into an empty folder", root.join(taken).display())));
        }
    }
    let kept = root.join(graph_path());
    std::fs::create_dir_all(kept.parent().expect("a file in a folder"))?;
    crate::local::ignore_state_dir(root)?;
    std::fs::write(&kept, &graph)?;
    let dir = root.join(OWN_DIR);
    std::fs::create_dir_all(&dir)?;
    if own.manifest != PackManifest::default() {
        std::fs::write(dir.join(pack::MANIFEST), toml::to_string(&own.manifest).map_err(|e| error(e.to_string()))?)?;
    }
    for (name, about, file) in &packs {
        pack::write_file(&dir.join(name), about, file)?;
    }
    feedback::hold(root, &settings.feedback)?;
    std::fs::write(root.join(CONFIG_FILE), toml)?;

    let workspace = Workspace::load(root)?;
    let mut store = workspace.open_store()?;
    for proposal in &settings.proposals {
        store.put_proposal(proposal)?;
    }
    for report in workspace.sync(&mut *store, &Default::default())? {
        if let SyncOutcome::Failed { error: why, .. } = report.outcome {
            return Err(error(format!("{}: {why}", report.source_id)));
        }
    }
    Ok(Restored {
        sources: store.sources()?.into_iter().map(|s| (s.source_id, s.record_count)).collect(),
        proposals: settings.proposals.len(),
        own_pack: own.source,
    })
}

fn graph_path() -> String {
    format!("{}/restored/{GRAPH}", STATE_DIR)
}

fn config_text(config: &Config) -> Result<String> {
    let mut table = toml::Table::try_from(config).map_err(|e| error(e.to_string()))?;
    table.retain(|_, value| value.as_table().is_none_or(|t| !t.is_empty()));
    let body = toml::to_string(&table).map_err(|e| error(e.to_string()))?;
    Ok(format!(
        "# Restored from an export by `teialo restore`. A source of kind \"{KIND}\" says what it\n# said then, and no more: to read it again, give it the kind and settings it had.\n# The file it reads is only on this machine, as it may hold what not everyone may see.\n\n{body}"
    ))
}

type Held = BTreeMap<String, (SourceState, Vec<Record>)>;

impl Settings {
    fn parse(text: &str) -> std::result::Result<Self, String> {
        let start: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if start.get("teialo").and_then(|v| v.as_str()) != Some("workspace") {
            return Err("it is not what `teialo export --all` writes".into());
        }
        // Before the rest: a later format may have other fields.
        if start.get("format").and_then(|v| v.as_u64()) != Some(FORMAT.into()) {
            return Err(format!("it has format {}, and this Teialo reads format {FORMAT}", start.get("format").unwrap_or_default()));
        }
        let settings: Self = serde_json::from_value(start).map_err(|e| e.to_string())?;
        settings.layouts.iter().try_for_each(Layout::check)?;
        Ok(settings)
    }

    /// For a team that had none, such as a graph a program made: somewhere for
    /// its choices and for new facts to go.
    fn new_pack(&self) -> OwnPack {
        let taken = |id: &str| self.sources.iter().any(|s| s.id == id);
        let source = std::iter::once("repo".to_string()).chain((2..).map(|n| format!("repo{n}"))).find(|id| !taken(id)).expect("one is free");
        OwnPack { source, manifest: PackManifest::default(), accepted: Vec::new() }
    }

    /// The `teialo.toml` of the workspace, checked against what the graph holds.
    fn config(&self, held: &Held) -> Result<Config> {
        let named: BTreeSet<&String> = self.sources.iter().map(|s| &s.id).collect();
        if named != held.keys().collect() || self.own_pack.as_ref().is_some_and(|own| !named.contains(&own.source)) {
            return Err(error(format!("{GRAPH} and {WORKSPACE} do not have the same sources: they are not of one export")));
        }
        let mut sources = Vec::new();
        for source in &self.sources {
            let (state, records) = &held[&source.id];
            if records.len() != source.facts {
                return Err(error(format!("{GRAPH} has {} of `{}`, and there were {}", count(records.len(), "fact"), source.id, source.facts)));
            }
            let own = self.own_pack.as_ref().is_some_and(|own| own.source == source.id);
            let mut settings = toml::Table::new();
            settings.insert("path".into(), if own { OWN_DIR.into() } else { graph_path().into() });
            if !own && source.role != SourceRole::default() {
                settings.insert("role".into(), toml::Value::try_from(source.role).map_err(|e| error(e.to_string()))?);
            }
            let kind = if own { "pack" } else { KIND };
            sources.push(SourceConfig { id: source.id.clone(), layer: state.layer, kind: kind.into(), settings });
        }
        let target = match &self.own_pack {
            Some(own) => own.source.clone(),
            None => {
                let new = self.new_pack().source;
                let settings = toml::Table::from_iter([("path".to_string(), OWN_DIR.into())]);
                sources.push(SourceConfig { id: new.clone(), layer: Layer::Repository, kind: "pack".into(), settings });
                new
            }
        };
        let config = Config {
            resolution: self.resolution.clone(),
            proposals: ProposalConfig { target: Some(target) },
            context: Default::default(),
            export: self.export.clone(),
            // Where the teams share files is this machine's to say.
            team: TeamConfig { shared: None, ..self.team.clone() },
            sources,
        };
        validate(&config)?;
        Ok(config)
    }

    /// The files of the team's own pack: name, what it says of itself, content.
    fn pack_files(&self, held: &Held) -> Vec<(&'static str, &'static str, PackFile)> {
        let mut accepted: BTreeMap<&ClaimId, Vec<&Accepted>> = BTreeMap::new();
        self.own_pack.iter().flat_map(|own| own.accepted.iter().rev()).for_each(|a| accepted.entry(&a.claim).or_default().push(a));
        let (mut reviewed, mut others) = (PackFile::default(), PackFile::default());
        for Record { claim, provenance } in self.own_pack.iter().flat_map(|own| &held[&own.source].1) {
            let from = accepted.get_mut(&claim.id()).and_then(Vec::pop);
            let Claim { subject, predicate, object, qualifiers, valid } = claim.clone();
            let def = ClaimDef {
                subject,
                predicate,
                object,
                qualifiers,
                valid,
                authority: Some(provenance.authority),
                rationale: provenance.rationale.clone(),
                attributed_to: provenance.attributed_to.clone(),
                proposal: from.and_then(|a| a.proposal.clone()),
                accepted_at: from.and_then(|a| a.accepted_at.clone()),
                evidence: from.map(|a| a.evidence.clone()).unwrap_or_default(),
            };
            if def.proposal.is_some() { reviewed.claims.push(def) } else { others.claims.push(def) }
        }
        let files = [
            (crate::proposals::ACCEPTED_FILE, crate::proposals::ABOUT, reviewed),
            (RESTORED_FILE, "This team's facts, from an export. Written by `teialo restore`; yours to edit.", others),
            (crate::meanings::FILE, crate::meanings::ABOUT, PackFile { meanings: self.meanings.clone(), ..Default::default() }),
            (layouts::FILE, layouts::ABOUT, PackFile { layouts: self.layouts.clone(), ..Default::default() }),
        ];
        files.into_iter().filter(|(.., f)| !f.claims.is_empty() || !f.meanings.is_empty() || !f.layouts.is_empty()).collect()
    }
}
