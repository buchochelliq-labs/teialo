//! Per-person settings and the line between shared and machine-local state.
//!
//! `teialo.toml`, `teialo.lock` and authored packs are shared through git. Facts
//! from external sources are not: every person syncs them into their own
//! `.teialo/` with their own access, so nobody sees facts they could not read
//! themselves and nothing synced is ever committed. `.teialo/local.toml` adjusts
//! sources for one machine without changing the shared configuration or lock.
//!
//! ```toml
//! [[source]]
//! id = "catalog"
//! enabled = false            # no access here; skip it
//!
//! [[source]]
//! id = "dbt"
//! command = ["/opt/catalog/bin/export", "--json"]
//! target_dir = "../shop/target"
//! ```

use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::kinds::SourceKinds;
use crate::workspace::{STATE_DIR, WorkspaceError};

pub const LOCAL_CONFIG: &str = "local.toml";

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalConfig {
    #[serde(default, rename = "source")]
    pub sources: Vec<LocalSource>,
}

#[derive(Debug, Deserialize)]
pub struct LocalSource {
    pub id: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Settings to use here instead of the shared ones, where the source's kind
    /// allows it ([`SourceKind::local_settings`](crate::kinds::SourceKind)).
    #[serde(flatten)]
    pub settings: toml::Table,
}

impl LocalConfig {
    pub fn read(root: &Path) -> Result<Self, WorkspaceError> {
        let path = root.join(STATE_DIR).join(LOCAL_CONFIG);
        if !path.is_file() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)?;
        toml::from_str(&text).map_err(|e| WorkspaceError::Config(format!("{}: {e}", path.display())))
    }

    /// Apply to the shared config.
    pub fn apply(self, config: &mut Config, kinds: &SourceKinds) -> Result<Applied, WorkspaceError> {
        let mut disabled = Vec::new();
        let mut own_commands = Vec::new();
        for local in self.sources {
            let source = config
                .sources
                .iter_mut()
                .find(|s| s.id == local.id)
                .ok_or_else(|| WorkspaceError::Config(format!("{LOCAL_CONFIG} names unknown source `{}`", local.id)))?;
            if local.enabled == Some(false) {
                disabled.push(local.id.clone());
                // Its kind may not even be known here.
                continue;
            }
            if local.settings.is_empty() {
                continue;
            }
            let allowed = kinds.get(&source.kind)?.local_settings();
            for (name, value) in local.settings {
                if !allowed.contains(&name.as_str()) {
                    return Err(WorkspaceError::Config(format!("{LOCAL_CONFIG}: `{name}` does not apply to {} source `{}`", source.kind, local.id)));
                }
                if name == "command" {
                    own_commands.push(local.id.clone());
                }
                source.settings.insert(name, value);
            }
        }
        config.sources.retain(|s| !disabled.contains(&s.id));
        config.resolution.priority.retain(|id| !disabled.contains(id));
        Ok(Applied { disabled, own_commands })
    }
}

/// What `.teialo/local.toml` changed.
#[derive(Debug, Default)]
pub struct Applied {
    /// Sources disabled on this machine.
    pub disabled: Vec<String>,
    /// Sources whose command this person set locally (trusted by definition).
    pub own_commands: Vec<String>,
}

pub const TRUST_FILE: &str = "trusted.toml";

/// Commands from shared configuration that this person reviewed and allowed.
///
/// Syncing must not run code just because a repository's `teialo.toml` names it:
/// cloning a repository and running `teialo sync` would otherwise execute whatever
/// it says. Trust is per source and per exact command, so a pulled change to a
/// command needs trusting again.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Trust {
    #[serde(default, rename = "trusted")]
    pub entries: Vec<TrustedCommand>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrustedCommand {
    pub source: String,
    pub command: Vec<String>,
    pub trusted_at: String,
}

impl Trust {
    pub fn read(root: &Path) -> Result<Self, WorkspaceError> {
        let path = root.join(STATE_DIR).join(TRUST_FILE);
        if !path.is_file() {
            return Ok(Self::default());
        }
        toml::from_str(&std::fs::read_to_string(&path)?).map_err(|e| WorkspaceError::Config(format!("{}: {e}", path.display())))
    }

    pub fn write(&self, root: &Path) -> Result<(), WorkspaceError> {
        let dir = root.join(STATE_DIR);
        std::fs::create_dir_all(&dir)?;
        let body = toml::to_string(self).map_err(|e| WorkspaceError::Config(e.to_string()))?;
        std::fs::write(dir.join(TRUST_FILE), format!("# Written by `teialo trust`. Commands from teialo.toml this machine allows to run.\n{body}"))?;
        Ok(())
    }

    pub fn allows(&self, source: &str, command: &[String]) -> bool {
        self.entries.iter().any(|t| t.source == source && t.command == command)
    }
}

/// Whether machine-local state is git-ignored: `None` outside a git repository.
pub fn state_dir_ignored(root: &Path) -> Option<bool> {
    // The trailing slash lets `.teialo/` patterns match before the directory exists.
    let output = Command::new("git").arg("-C").arg(root).args(["check-ignore", "-q", &format!("{STATE_DIR}/")]).output().ok()?;
    match output.status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// Add `.teialo/` to the repository's `.gitignore` if it is not ignored yet.
pub fn ignore_state_dir(root: &Path) -> std::io::Result<bool> {
    if state_dir_ignored(root) == Some(true) {
        return Ok(false);
    }
    let path = root.join(".gitignore");
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    if text.lines().any(|l| l.trim() == ".teialo/" || l.trim() == "/.teialo/") {
        return Ok(false);
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("# Machine-local ontology state: synced external facts, pending proposals.\n.teialo/\n");
    std::fs::write(path, text)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignore_is_added_once_and_detected_by_git() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Command::new("git").arg("-C").arg(dir.path()).args(["init", "-q"]).status().unwrap().success());
        std::fs::write(dir.path().join(".gitignore"), "target").unwrap();
        assert_eq!(state_dir_ignored(dir.path()), Some(false));
        assert!(ignore_state_dir(dir.path()).unwrap());
        assert!(!ignore_state_dir(dir.path()).unwrap());
        assert_eq!(state_dir_ignored(dir.path()), Some(true));
        assert!(std::fs::read_to_string(dir.path().join(".gitignore")).unwrap().starts_with("target\n"));
    }

    #[test]
    fn outside_git_the_answer_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(state_dir_ignored(dir.path()), None);
    }
}
