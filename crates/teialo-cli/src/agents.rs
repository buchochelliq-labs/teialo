//! `teialo init --agents`: connect coding agents to the ontology.
//!
//! Each agent gets the `teialo` MCP server, the skills, and a pointer to the
//! context digest. An [`Extension`] adds the same for another tool the agents
//! should use next to Teialo. The digest is per person: `teialo sync` writes it to
//! `.teialo/context.md`, which is git-ignored, so the shared files only point to
//! it. Setup is idempotent: JSON configs are merged and Markdown sections are
//! replaced between markers, so it can be re-run after an upgrade.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};

/// Where `teialo sync` writes the digest, relative to the workspace root.
pub const DIGEST_PATH: &str = ".teialo/context.md";

// Copies of the repository's skills/ and .github/agents/, inside the crate so the
// published package carries them (crates.io packages only the crate's directory).
// tests/assets.rs fails when a copy drifts from its source.
const GROUNDING_SKILL: &str = include_str!("../assets/skills/ontology-grounding/SKILL.md");
const DERIVE_SKILL: &str = include_str!("../assets/skills/derive-facts/SKILL.md");
const STENO_SKILL: &str = include_str!("../assets/skills/steno/SKILL.md");
const MODELLING_AGENT: &str = include_str!("../assets/agents/ontology-modelling.agent.md");

const BEGIN: &str = "<!-- teialo:begin (written by `teialo init --agents`; edits inside are replaced) -->";
const END: &str = "<!-- teialo:end -->";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    ClaudeCode,
    Copilot,
    Generic,
}

impl std::str::FromStr for Agent {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "claude-code" => Ok(Agent::ClaudeCode),
            "copilot" => Ok(Agent::Copilot),
            "generic" => Ok(Agent::Generic),
            other => bail!("unknown agent `{other}`: use claude-code, copilot or generic"),
        }
    }
}

/// An MCP server an agent starts over stdio.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    command: String,
    #[serde(default)]
    args: Vec<String>,
}

/// The file `--extension` names: what agents need to use another tool next to
/// Teialo. docs/PLUGINS.md documents it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExtensionFile {
    /// Names the skill's folder and the section in the agents' instructions.
    name: String,
    /// Markdown for the agents' instructions (`CLAUDE.md`, `AGENTS.md`, …).
    instructions: String,
    /// A `SKILL.md`, relative to this file.
    #[serde(default)]
    skill: Option<String>,
    #[serde(default)]
    mcp_servers: BTreeMap<String, Server>,
}

/// An [`ExtensionFile`], checked and with its skill read.
#[derive(Debug)]
pub struct Extension {
    name: String,
    instructions: String,
    skill: Option<String>,
    mcp_servers: BTreeMap<String, Server>,
}

impl Extension {
    pub fn read(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("cannot read extension {}", path.display()))?;
        let file: ExtensionFile = toml::from_str(&text).with_context(|| format!("extension {}", path.display()))?;
        // The name becomes a folder and part of a marker.
        if file.name.is_empty() || !file.name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            bail!("extension {}: name `{}` must be lowercase ASCII letters, digits or -", path.display(), file.name);
        }
        if ["ontology-grounding", "derive-facts", "steno"].contains(&file.name.as_str()) || file.mcp_servers.contains_key("teialo") {
            bail!("extension {}: it cannot replace Teialo's own skills or MCP server", path.display());
        }
        if file.instructions.contains("<!-- teialo:") {
            bail!("extension {}: `instructions` cannot contain Teialo's section markers", path.display());
        }
        let skill = match &file.skill {
            Some(skill) => {
                let skill = path.parent().unwrap_or(Path::new(".")).join(skill);
                Some(std::fs::read_to_string(&skill).with_context(|| format!("cannot read extension skill {}", skill.display()))?)
            }
            None => None,
        };
        Ok(Self { name: file.name, instructions: file.instructions, skill, mcp_servers: file.mcp_servers })
    }
}

/// Every MCP server to add: Teialo's, then the extensions'.
fn servers(extensions: &[Extension]) -> Vec<(String, Server)> {
    let teialo = ("teialo".to_string(), Server { command: "teialo".into(), args: vec!["mcp".into()] });
    std::iter::once(teialo).chain(extensions.iter().flat_map(|e| e.mcp_servers.clone())).collect()
}

/// Add `servers` to an MCP config's `key` object, keeping every server
/// already there.
fn merge_servers(path: &Path, key: &str, servers: &[(String, Server)], entry: impl Fn(&Server) -> Value) -> Result<()> {
    let mut config: Value = match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).with_context(|| format!("{} is not valid JSON", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e.into()),
    };
    let existing = config.as_object_mut().context("MCP config is not a JSON object")?.entry(key).or_insert_with(|| json!({}));
    let existing = existing.as_object_mut().with_context(|| format!("`{key}` in {} is not an object", path.display()))?;
    for (name, server) in servers {
        existing.entry(name).or_insert_with(|| entry(server));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(&config)? + "\n")?;
    Ok(())
}

/// Replace the section of a Markdown file between `begin` and `end`, or append it.
fn upsert_section(path: &Path, begin: &str, end: &str, body: &str) -> Result<()> {
    let section = format!("{begin}\n{}\n{end}\n", body.trim());
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let updated = match (text.find(begin), text.find(end)) {
        (Some(from), Some(to)) if to > from => format!("{}{section}{}", &text[..from], text[to + end.len()..].trim_start_matches('\n')),
        _ if text.is_empty() => section,
        _ => format!("{}\n\n{section}", text.trim_end()),
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, updated)?;
    Ok(())
}

fn write(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, text)?;
    Ok(())
}

/// Teialo's section of an instructions file, then each extension's own. An
/// extension's stays when `init` is run again without it, so what `section`
/// makes of an extension must not be needed in `body`.
fn write_instructions(path: &Path, body: &str, extensions: &[Extension], section: impl Fn(&Extension) -> String) -> Result<()> {
    upsert_section(path, BEGIN, END, body)?;
    for extension in extensions {
        let begin = format!("<!-- teialo:begin:{} (written by `teialo init --agents`; edits inside are replaced) -->", extension.name);
        upsert_section(path, &begin, &format!("<!-- teialo:end:{} -->", extension.name), &section(extension))?;
    }
    Ok(())
}

/// An extension's instructions, for an agent whose MCP config lists its servers.
fn instructions(extension: &Extension) -> String {
    extension.instructions.clone()
}

/// An extension's instructions and how to start its MCP servers, for agents
/// without an MCP config to list them.
fn instructions_with_servers(extension: &Extension) -> String {
    let commands: Vec<String> =
        extension.mcp_servers.values().map(|s| format!("`{}`", [std::slice::from_ref(&s.command), &s.args].concat().join(" "))).collect();
    match commands.len() {
        0 => extension.instructions.clone(),
        _ => format!("{}\n\nMCP servers (stdio): {}.", extension.instructions.trim(), commands.join(", ")),
    }
}

/// Teialo's skills and the extensions', under `dir`; returns the files written.
fn write_skills(root: &Path, dir: &str, extensions: &[Extension]) -> Result<Vec<String>> {
    let own = [("ontology-grounding", GROUNDING_SKILL), ("derive-facts", DERIVE_SKILL), ("steno", STENO_SKILL)];
    let added = extensions.iter().filter_map(|e| Some((e.name.as_str(), e.skill.as_deref()?)));
    own.into_iter()
        .chain(added)
        .map(|(name, text)| {
            let path = format!("{dir}/{name}/SKILL.md");
            write(&root.join(&path), text)?;
            Ok(path)
        })
        .collect()
}

/// The Copilot agent, allowed to use `servers` as well as the tools its file
/// already lists, so a server added earlier is not lost.
fn copilot_agent(existing: Option<&str>, servers: &[(String, Server)]) -> String {
    let tools_line = |text: &str| text.lines().find(|l| l.starts_with("tools: [")).map(str::to_string);
    let line = tools_line(MODELLING_AGENT).expect("the agent lists its tools");
    let mut tools: Vec<String> = Vec::new();
    let listed = existing.and_then(tools_line).unwrap_or_default();
    let quoted = |line: &str| line.split('\'').skip(1).step_by(2).map(str::to_string).collect::<Vec<_>>();
    for tool in quoted(&line).into_iter().chain(servers.iter().map(|(name, _)| format!("{name}/*"))).chain(quoted(&listed)) {
        if !tools.contains(&tool) {
            tools.push(tool);
        }
    }
    let tools: Vec<String> = tools.iter().map(|t| format!("'{t}'")).collect();
    MODELLING_AGENT.replacen(&line, &format!("tools: [{}]", tools.join(", ")), 1)
}

/// What every agent is told about the ontology and where `teialo sync` writes
/// its digest (the configured `[context] path`).
fn pointer(digest: &str) -> String {
    format!(
        "## Team ontology\n\n\
         This repository has a team ontology (`teialo.toml`): agreed definitions, grains, \
         standards and decisions, each with its source. Ground data-modelling answers in \
         it through the `teialo` MCP server. Your own digest of the team's facts is in \
         `{digest}` after `teialo sync`; it is per person and never committed."
    )
}

/// Set up `agent` in the workspace at `root`, with `extensions`, pointing it at
/// the digest `teialo sync` writes to `digest`; returns the files written.
pub fn setup(root: &Path, agent: Agent, digest: &str, extensions: &[Extension]) -> Result<Vec<String>> {
    let pointer = pointer(digest);
    let servers = servers(extensions);
    let mut written = Vec::new();
    match agent {
        Agent::ClaudeCode => {
            merge_servers(&root.join(".mcp.json"), "mcpServers", &servers, |s| json!({ "command": s.command, "args": s.args }))?;
            written.push(".mcp.json".into());
            written.extend(write_skills(root, ".claude/skills", extensions)?);
            // CLAUDE.md imports the digest; a teammate who has not synced yet
            // simply has no file to import.
            write_instructions(&root.join("CLAUDE.md"), &format!("{pointer}\n\n@{digest}"), extensions, instructions)?;
            written.push("CLAUDE.md".into());
        }
        Agent::Copilot => {
            merge_servers(&root.join(".vscode/mcp.json"), "servers", &servers, |s| json!({ "type": "stdio", "command": s.command, "args": s.args }))?;
            written.push(".vscode/mcp.json".into());
            let agent = ".github/agents/ontology-modelling.agent.md";
            let existing = std::fs::read_to_string(root.join(agent)).ok();
            write(&root.join(agent), &copilot_agent(existing.as_deref(), &servers))?;
            written.push(agent.into());
            written.extend(write_skills(root, ".github/skills", extensions)?);
            write_instructions(&root.join(".github/copilot-instructions.md"), &format!("{pointer} Read it before answering."), extensions, instructions)?;
            written.push(".github/copilot-instructions.md".into());
        }
        Agent::Generic => {
            write_instructions(
                &root.join("AGENTS.md"),
                &format!(
                    "{pointer} Read it before answering.\n\nMCP server (stdio): `teialo mcp`. Without MCP, `teialo search`, \
                     `teialo show <id>` and `teialo neighbors <id>` read the same facts."
                ),
                extensions,
                instructions_with_servers,
            )?;
            written.push("AGENTS.md".into());
        }
    }
    Ok(written)
}
