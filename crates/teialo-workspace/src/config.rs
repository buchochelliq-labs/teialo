use serde::{Deserialize, Serialize};
use teialo_core::{Layer, ResolutionMode};

pub const CONFIG_FILE: &str = "teialo.toml";

/// `teialo.toml`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub resolution: ResolutionConfig,
    #[serde(default)]
    pub proposals: ProposalConfig,
    #[serde(default)]
    pub context: ContextConfig,
    #[serde(default)]
    pub export: ExportConfig,
    #[serde(default)]
    pub team: TeamConfig,
    #[serde(default, rename = "source")]
    pub sources: Vec<SourceConfig>,
}

/// Who this team is to the others it shares facts with: see [`crate::sharing`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamConfig {
    /// Shown to the other teams with every fact this team publishes.
    #[serde(default)]
    pub name: Option<String>,
    /// What the name is in ids; made from it by default.
    #[serde(default)]
    pub id: Option<String>,
    /// The folder the teams share, relative to the workspace root.
    #[serde(default)]
    pub shared: Option<String>,
    /// Count which borrowed facts agents here are given: see
    /// [`crate::feedback`]. The counts stay on each machine until shared.
    #[serde(default)]
    pub usage: bool,
    /// Give agents a tool to say whether a borrowed fact helped.
    #[serde(default)]
    pub agent_ratings: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolutionConfig {
    #[serde(default)]
    pub mode: ResolutionMode,
    /// Source ids, highest priority first.
    #[serde(default)]
    pub priority: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalConfig {
    /// Pack source that receives accepted proposals. Defaults to the first
    /// repository-layer pack source.
    #[serde(default)]
    pub target: Option<String>,
}

/// Where `teialo sync` keeps the context digest fresh for agents.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextConfig {
    /// File the digest is written to after each sync, relative to the
    /// workspace root (e.g. `.teialo/context.md`). Unset: no digest is written.
    #[serde(default)]
    pub path: Option<String>,
    /// Longest digest in characters (about four per token).
    #[serde(default)]
    pub max_chars: Option<usize>,
}

/// How `teialo export` names what is in the workspace.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportConfig {
    /// An address the team controls, ending in `/` or `#`: the entity
    /// `concept:order` is exported as `<base>concept:order`. Without one, the
    /// names mean nothing outside this workspace.
    #[serde(default)]
    pub base: Option<String>,
    /// The address of the licence that the links in an SSSOM export are under,
    /// such as `https://creativecommons.org/licenses/by/4.0/`.
    #[serde(default)]
    pub license: Option<String>,
}

/// A `[[source]]` table.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceConfig {
    pub id: String,
    pub layer: Layer,
    /// Name of a registered kind: see [`crate::kinds`].
    pub kind: String,
    /// The kind's own settings: everything else in the table.
    #[serde(flatten)]
    pub settings: toml::Table,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_each_sources_own_settings() {
        let config: Config = toml::from_str(
            r#"
            [resolution]
            mode = "preserve"
            priority = ["repo", "core"]

            [[source]]
            id = "core"
            layer = "central"
            kind = "git"
            url = "https://example.com/ontology.git"
            path = "packs/data-modelling"

            [[source]]
            id = "repo"
            layer = "repository"
            kind = "pack"
            path = ".ontology"

            [[source]]
            id = "tables"
            layer = "repository"
            kind = "from_a_plugin"
            target_dir = "target"

            [[source]]
            id = "catalog"
            layer = "repository"
            kind = "command"
            command = ["python", "export.py"]

            [[source]]
            id = "research"
            layer = "local"
            kind = "wiki"
            path = "~/wiki/topics/metrics"
            "#,
        )
        .unwrap();
        assert_eq!(config.resolution.mode, ResolutionMode::Preserve);
        assert_eq!(config.sources.iter().map(|s| s.kind.as_str()).collect::<Vec<_>>(), ["git", "pack", "from_a_plugin", "command", "wiki"]);
        assert_eq!(
            config.sources[0].settings,
            toml::toml! { url = "https://example.com/ontology.git"
            path = "packs/data-modelling" }
        );
        assert_eq!(config.sources[3].settings["command"].as_array().unwrap().len(), 2);
    }
}
