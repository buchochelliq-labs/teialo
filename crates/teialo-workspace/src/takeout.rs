//! Everything a person can take out of Teialo, in one folder, and back in.
//!
//! [`Graph::plan_takeout`](crate::graph::Graph::plan_takeout) makes the files in
//! memory and says what each holds and cannot say; [`Takeout::write`] puts them
//! in a folder. It needs no network and no account.
//!
//! - `graph.jsonld`: every fact as its source gave it ([`crate::export`]).
//! - `workspace.json`: what is not a fact and still changes an answer: which source
//!   wins, what words mean to the team, proposals and what other teams said.
//! - Where they fit, the same facts for other tools: SKOS, DCAT, SSSOM, ODCS.
//! - `README.md`: what is in each, and what is not.
//!
//! The first two are the whole of it: [`restore`] makes a workspace from them
//! that gives the same answers. `docs/VOCABULARY.md` specifies both.
//!
//! Here and in [`crate::export`], what is taken out is named field by field and
//! never with `..`, so a new field does not compile until someone decides
//! how it leaves.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use teialo_core::{Claim, ClaimId, Page, Record, Source, SourceError, SourceInfo};
use teialo_store::{SourceState, Store, StoredProposal};

use crate::behaviours::Behaviours;
use crate::config::{Config, ExportConfig, ResolutionConfig, TeamConfig};
use crate::evidence::Evidence;
use crate::export::{self, ExportRequest, count};
use crate::feedback::{self, Feedback};
use crate::kinds::{ConfiguredSource, SourceContext, SourceRole};
use crate::layouts::{self, Layout};
use crate::pack::{self, ClaimDef, PackFile, PackManifest};
use crate::workspace::{Result, Workspace, WorkspaceError};

#[cfg(feature = "sqlite")]
mod restore;
#[cfg(feature = "sqlite")]
pub use restore::{Restored, restore};

/// The `kind` of a source that reads its facts from an export.
pub const KIND: &str = "export";
/// The version of `workspace.json` this build writes and reads.
pub const FORMAT: u32 = 1;
const GRAPH: &str = "graph.jsonld";
const WORKSPACE: &str = "workspace.json";

fn error(message: impl Into<String>) -> WorkspaceError {
    WorkspaceError::Config(message.into())
}

/// How to take everything out.
#[derive(Clone, Debug, Default)]
pub struct TakeoutRequest {
    /// With the facts that `onto:scope` limits, in the two files that hold
    /// everything. Those for other tools never have them.
    pub restricted: bool,
    /// What ids become IRIs under, in place of the workspace's `[export] base`.
    pub base: Option<String>,
}

/// The files, ready to write.
#[derive(Clone, Debug, Serialize)]
pub struct Takeout {
    pub files: Vec<TakeoutFile>,
    /// Facts by source.
    pub sources: BTreeMap<String, usize>,
    /// The facts that `onto:scope` limits, each as `subject predicate`.
    pub restricted: Vec<String>,
    /// Whether those are in the files.
    pub with_restricted: bool,
    /// What is in none of the files.
    pub not_here: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TakeoutFile {
    pub name: String,
    pub holds: String,
    /// What it could not say, a sentence each.
    pub losses: Vec<String>,
    #[serde(skip)]
    text: Vec<u8>,
}

/// `workspace.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// Always `workspace`.
    teialo: String,
    format: u32,
    exported_at: String,
    resolution: ResolutionConfig,
    export: ExportConfig,
    team: TeamConfig,
    /// In the order of `teialo.toml`.
    sources: Vec<HeldSource>,
    /// The pack the team writes its own facts in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    own_pack: Option<OwnPack>,
    /// Word → what it means to the team.
    meanings: BTreeMap<String, String>,
    layouts: Vec<Layout>,
    proposals: Vec<StoredProposal>,
    feedback: Vec<Feedback>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HeldSource {
    id: String,
    role: SourceRole,
    facts: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnPack {
    source: String,
    manifest: PackManifest,
    /// Facts accepted from a proposal, or read in code.
    accepted: Vec<Accepted>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Accepted {
    claim: ClaimId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proposal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accepted_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    evidence: Vec<Evidence>,
}

fn records(store: &dyn Store) -> Result<Vec<Record>> {
    let mut out = Vec::new();
    for id in store.subjects()? {
        out.extend(store.records_about(&id)?);
    }
    Ok(out)
}

/// The files for `full`; `open` is the same store without anything
/// `onto:scope` limits.
pub(crate) fn plan(ws: &Workspace, full: &dyn Store, open: &dyn Store, request: &TakeoutRequest) -> Result<Takeout> {
    let chosen = if request.restricted { full } else { open };
    let export = ExportRequest { sources: None, base: request.base.clone() };
    let mut not_here = Vec::new();

    let mut graph = Vec::new();
    let report = export::jsonld(ws, chosen, &export, &mut graph)?;
    let settings = settings(ws, full, chosen, request, &mut not_here)?;
    let mut text = serde_json::to_vec_pretty(&settings).map_err(|e| error(e.to_string()))?;
    text.push(b'\n');
    let total = report.sources.values().sum();
    let mut files = vec![
        TakeoutFile {
            name: GRAPH.into(),
            holds: format!("every fact as its source gave it, with who said it, how sure they are, and when it holds: {}", count(total, "fact")),
            losses: vec![],
            text: graph,
        },
        TakeoutFile {
            name: WORKSPACE.into(),
            holds: format!(
                "what is not a fact and changes an answer: which source wins, {}, {}, {}, and what teams said of each other's facts",
                count(settings.meanings.len(), "chosen meaning"),
                count(settings.layouts.len(), "page layout"),
                count(settings.proposals.len(), "proposal"),
            ),
            losses: vec![],
            text,
        },
    ];

    let mut add = |name: &str, holds: String, losses: Vec<String>, text: Vec<u8>| files.push(TakeoutFile { name: name.into(), holds, losses, text });
    let mut text = Vec::new();
    let skos = crate::rdf::write::skos(ws, open, &export, &mut text)?;
    if skos.terms > 0 {
        add("glossary.ttl", format!("the glossary, for glossary tools (SKOS): {}", count(skos.terms, "term")), skos.losses(), text);
    }
    let mut text = Vec::new();
    let dcat = crate::rdf::write::dcat(ws, open, &export, &mut text)?;
    if dcat.catalogs + dcat.datasets + dcat.services > 0 {
        let holds = format!("the data catalog, for catalog tools (DCAT): {}", count(dcat.datasets, "dataset"));
        add("catalog.ttl", holds, dcat.losses(), text);
    }
    let mut text = Vec::new();
    let sssom = crate::sssom::write::tsv(ws, open, &export, &mut text)?;
    if sssom.links > 0 {
        add("links.sssom.tsv", format!("links between glossaries (SSSOM): {}", count(sssom.links, "link")), sssom.losses(), text);
    }
    // Only with a pack that says what a table is.
    if Behaviours::load(ws, open)?.tables().is_some() {
        let mut text = Vec::new();
        let odcs = crate::odcs::write::contract(ws, open, &export, &[], &mut text)?;
        if odcs.tables > 0 {
            add("contract.odcs.yaml", format!("a draft data contract (ODCS): {}", count(odcs.tables, "table")), odcs.losses(), text);
        }
    }

    let shown: BTreeSet<_> = records(open)?.iter().map(key).collect();
    let mut restricted: Vec<String> =
        records(full)?.iter().filter(|r| !shown.contains(&key(r))).map(|r| format!("{} {}", r.claim.subject, r.claim.predicate)).collect();
    restricted.sort();
    not_here.push("where sources are read from: the paths, addresses and commands in teialo.toml, and the versions pinned in teialo.lock".into());
    not_here.push("how your own pack's files are arranged, and the comments in them: keep the pack itself too".into());
    let mut out = Takeout { files, sources: report.sources, restricted, with_restricted: request.restricted, not_here };
    if !out.restricted.is_empty() {
        let n = count(out.restricted.len(), "restricted fact");
        out.not_here.push(match request.restricted {
            true => format!("in the files for other tools: {n}, which only {GRAPH} has"),
            false => format!("{n}: `onto:scope` limits who may read them"),
        });
    }
    let readme = out.readme(&settings.exported_at);
    out.files.insert(0, TakeoutFile { name: "README.md".into(), holds: "what is in each file, and what is not".into(), losses: vec![], text: readme.into() });
    Ok(out)
}

/// What names a record apart from its source's other ones.
fn key(record: &Record) -> (String, ClaimId) {
    (record.provenance.source_id.clone(), record.claim.id())
}

fn settings(ws: &Workspace, full: &dyn Store, chosen: &dyn Store, request: &TakeoutRequest, not_here: &mut Vec<String>) -> Result<Settings> {
    let Config { resolution, proposals: _, context: _, export, team, sources: configured } = ws.config.clone();
    let ResolutionConfig { mode, mut priority } = resolution;
    let ExportConfig { base, license } = export;
    let TeamConfig { name, id, shared: _, usage, agent_ratings } = team;
    let states = chosen.sources()?;
    let place = |s: &SourceState| configured.iter().position(|c| c.id == s.source_id).unwrap_or(usize::MAX);
    let mut order: Vec<&SourceState> = states.iter().collect();
    order.sort_by_key(|s| place(s));
    let known = |id: &str| states.iter().any(|s| s.source_id == id);
    let missing: Vec<&str> = configured.iter().map(|c| c.id.as_str()).chain(ws.disabled.iter().map(String::as_str)).filter(|id| !known(id)).collect();
    if !missing.is_empty() {
        not_here.push(format!("what these sources say, as they are not synced on this machine: {}", missing.join(", ")));
    }
    priority.retain(|id| known(id));

    // A thing this file may not name is one that only the whole store has.
    let hidden = |id: &str| -> Result<bool> { Ok(full.entity_exists(id)? && !chosen.entity_exists(id)?) };
    let (mut meanings, mut layouts) = (BTreeMap::new(), Vec::new());
    let mut left_out = 0;
    for (word, meaning) in crate::meanings::choices(ws)? {
        if hidden(&word)? || hidden(&meaning)? {
            left_out += 1;
        } else {
            meanings.insert(word, meaning);
        }
    }
    for layout in layouts::load(ws)?.into_values() {
        let mut named = std::iter::once(&layout.for_type).chain(layout.sections.iter().flat_map(|s| &s.show));
        if named.try_fold(false, |any, id| Ok::<_, WorkspaceError>(any || hidden(id)?))? {
            left_out += 1;
        } else {
            layouts.push(layout);
        }
    }
    if left_out > 0 {
        not_here.push(format!("{} that names something restricted", count(left_out, "chosen meaning or page layout")));
    }

    let held: BTreeSet<(String, ClaimId)> = records(chosen)?.iter().map(key).collect();
    let (feedback, dropped) = feedback::about(ws, |source, claim| held.contains(&(source.to_string(), claim.to_string())));
    if dropped > 0 {
        not_here.push(format!("what teams said of {} that this workspace does not have, or not any more", count(dropped, "fact")));
    }
    if !ws.root.as_os_str().is_empty() && !feedback::waiting(ws)?.is_empty() {
        not_here.push("counts and ratings that wait on this machine: `teialo feedback send` shares them first".into());
    }
    let mut proposals = Vec::new();
    for proposal in chosen.proposals(None)? {
        let named = [&proposal.payload["subject"], &proposal.payload["object"]["entity"], &proposal.payload["predicate"]];
        let named = named.into_iter().filter_map(|id| id.as_str());
        if !named.map(hidden).collect::<Result<Vec<bool>>>()?.contains(&true) {
            proposals.push(proposal);
        }
    }
    let unseen = full.proposals(None)?.len() - proposals.len();
    if unseen > 0 {
        not_here.push(format!("{} about something restricted", count(unseen, "proposal")));
    }
    let own_pack = own_pack(ws, &held)?;
    if own_pack.as_ref().is_some_and(|own| own.accepted.iter().any(|a| !a.evidence.is_empty())) {
        not_here.push("the code that facts were read from: only the file, the lines and a fingerprint are kept".into());
    }
    Ok(Settings {
        teialo: "workspace".into(),
        format: FORMAT,
        exported_at: ws.now(),
        resolution: ResolutionConfig { mode, priority },
        export: ExportConfig { base: request.base.clone().or(base), license },
        team: TeamConfig { name, id, shared: None, usage, agent_ratings },
        sources: order
            .into_iter()
            .map(|s| HeldSource { id: s.source_id.clone(), role: ws.source_role(&s.source_id).unwrap_or_default(), facts: s.record_count })
            .collect(),
        own_pack,
        meanings,
        layouts,
        proposals,
        feedback,
    })
}

fn own_pack(ws: &Workspace, held: &BTreeSet<(String, ClaimId)>) -> Result<Option<OwnPack>> {
    let Ok((source, dir)) = ws.proposal_target() else { return Ok(None) };
    let mut accepted = Vec::new();
    for (_, file) in pack::read_files(&dir)? {
        // The first four are facts, the next two are read on their own.
        let PackFile { predicates: _, types: _, entities: _, behaviours: _, layouts: _, meanings: _, claims } = file;
        for def in claims {
            // Of its record: how sure, why and by whom.
            let ClaimDef { subject, predicate, object, qualifiers, valid, authority: _, rationale: _, attributed_to: _, proposal, accepted_at, evidence } = def;
            let claim = Claim { subject, predicate, object, qualifiers, valid }.id();
            let told = proposal.is_some() || accepted_at.is_some() || !evidence.is_empty();
            if told && held.contains(&(source.id.clone(), claim.clone())) {
                accepted.push(Accepted { claim, proposal, accepted_at, evidence });
            }
        }
    }
    Ok(Some(OwnPack { source: source.id.clone(), manifest: pack::read_manifest(&dir)?, accepted }))
}

impl TakeoutFile {
    pub fn content(&self) -> &[u8] {
        &self.text
    }
}

impl Takeout {
    fn readme(&self, now: &str) -> String {
        let line = |text: &str| text.replace(['\n', '\r'], " ");
        let mut out = format!("# Everything from a Teialo workspace\n\nWritten on {}. You need no Teialo to read it.\n\n", now.get(..10).unwrap_or(now));
        out += &format!("`{GRAPH}` and `{WORKSPACE}` are the whole of it. The other files say part of it again, for tools that read those standards.\n\n");
        for file in &self.files {
            out += &format!("## {}\n\nHolds {}.\n\n", file.name, line(&file.holds));
            if !file.losses.is_empty() {
                out += "What it cannot say:\n\n";
                file.losses.iter().for_each(|loss| out += &format!("- {}\n", line(loss)));
                out.push('\n');
            }
        }
        out += "## Not in any file\n\n";
        self.not_here.iter().for_each(|what| out += &format!("- {}\n", line(what)));
        out += &format!(
            "\n## Reading it\n\n\
             `{GRAPH}` is JSON-LD 1.1, a W3C standard, with one named graph per source. In each, every fact is an `rdf:Statement`\n\
             with `rdf:subject`, `rdf:predicate` and `rdf:object`, and what is known about the fact beside them. What holds now is\n\
             also said plainly, in the terms of SKOS, DCAT and PROV-O where there is one. Sources that disagree each say so in their own graph.\n\n\
             `{WORKSPACE}` is plain JSON. Its `resolution.priority` lists the sources that win a disagreement, first one first.\n\n\
             Both are specified in https://github.com/buchochelliq-labs/teialo/blob/main/docs/VOCABULARY.md\n\n\
             ## Putting it back\n\n`teialo --root <an empty folder> restore <this folder>`\n"
        );
        out
    }

    /// Put the files in `dir`, a new or empty folder.
    pub fn write(&self, dir: &Path) -> Result<()> {
        if dir.exists() && (!dir.is_dir() || std::fs::read_dir(dir)?.next().is_some()) {
            return Err(error(format!("{} is not empty: give a new folder, so that old files are not taken for part of this", dir.display())));
        }
        std::fs::create_dir_all(dir)?;
        for file in &self.files {
            std::fs::write(dir.join(&file.name), &file.text)?;
        }
        Ok(())
    }
}

// ---- Back in, as a source ----

/// `[[source]] kind = "export"`: the facts a source had when it was exported.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Exported {
    path: String,
    #[serde(default)]
    role: SourceRole,
}

impl ConfiguredSource for Exported {
    fn open(&self, cx: &SourceContext) -> Result<Box<dyn Source>> {
        Ok(Box::new(ExportedSource { info: cx.info.clone(), path: cx.resolve_path(&self.path) }))
    }

    fn role(&self) -> SourceRole {
        self.role
    }
}

struct ExportedSource {
    info: SourceInfo,
    path: PathBuf,
}

impl Source for ExportedSource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    fn fetch(&self, _cursor: Option<&str>) -> std::result::Result<Page, SourceError> {
        let (source_id, path) = (self.info.id.clone(), self.path.display());
        let text = std::fs::read_to_string(&self.path)
            .map_err(|e| SourceError::Unavailable { source_id: source_id.clone(), message: format!("cannot read {path}: {e}") })?;
        let invalid = |message: String| SourceError::Invalid { source_id: source_id.clone(), message: format!("{path}: {message}") };
        let (state, mut records) =
            export::read(&text).map_err(invalid)?.remove(&source_id).ok_or_else(|| invalid(format!("it has no source `{source_id}`")))?;
        records.iter_mut().for_each(|r| r.provenance.layer = self.info.layer);
        Ok(Page { records, version: state.version, as_of: Some(state.synced_at), ..Page::default() })
    }
}
