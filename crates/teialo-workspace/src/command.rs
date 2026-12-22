//! The universal adapter: any provider that can print JSON lines.
//!
//! Each stdout line is a [`CommandRecord`]; the first may be a [`Header`]
//! instead. `docs/PLUGINS.md` documents the format. The command never chooses its own
//! `source_id` or layer; those come from `teialo.toml`, so an adapter cannot
//! impersonate another source. Commands only run on an explicit `teialo sync`,
//! never from an agent-facing tool.

use std::path::PathBuf;
use std::process::Command;

use serde::Deserialize;
use teialo_core::digest::hex_sha256;
use teialo_core::{Authority, Claim, Layer, Page, Provenance, Record, Source, SourceError, SourceInfo};

/// The version of the line format this build reads. A field a command must not
/// send to an older Teialo needs a new version. Commands find it in
/// `TEIALO_PROTOCOL`.
pub const PROTOCOL: u32 = 1;

/// An optional first line about the output as a whole.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    /// The line format, [`PROTOCOL`] without a header.
    pub protocol: u32,
    /// Version of the snapshot (a revision, an ETag); a hash of the output
    /// when not given.
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandRecord {
    pub claim: Claim,
    #[serde(default)]
    pub authority: Option<Authority>,
    #[serde(default)]
    pub locator: Option<String>,
    #[serde(default)]
    pub source_version: Option<String>,
    #[serde(default)]
    pub rationale: Option<String>,
}

pub struct CommandSource {
    pub id: String,
    pub layer: Layer,
    pub command: Vec<String>,
    pub cwd: PathBuf,
    pub authority: Authority,
}

impl Source for CommandSource {
    fn info(&self) -> SourceInfo {
        SourceInfo { id: self.id.clone(), kind: "command".into(), layer: self.layer }
    }

    fn fetch(&self, _cursor: Option<&str>) -> Result<Page, SourceError> {
        let unavailable = |message: String| SourceError::Unavailable { source_id: self.id.clone(), message };
        let (program, args) = self.command.split_first().ok_or_else(|| unavailable("empty command".into()))?;
        let output = Command::new(program)
            .args(args)
            .current_dir(&self.cwd)
            .env("TEIALO_PROTOCOL", PROTOCOL.to_string())
            .output()
            .map_err(|e| unavailable(format!("cannot run {program}: {e}")))?;
        if !output.status.success() {
            return Err(unavailable(format!("{program} exited with {}: {}", output.status, String::from_utf8_lossy(&output.stderr).trim())));
        }
        let stdout = String::from_utf8(output.stdout).map_err(|e| SourceError::Invalid { source_id: self.id.clone(), message: e.to_string() })?;
        let invalid = |index: usize, message: String| SourceError::Invalid { source_id: self.id.clone(), message: format!("line {}: {message}", index + 1) };
        let mut lines = stdout.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()).peekable();
        let mut version = None;
        if let Some((index, line)) = lines.peek().copied()
            && let Some(protocol) = serde_json::from_str::<serde_json::Value>(line).ok().and_then(|v| v.get("protocol").cloned())
        {
            // Before the rest of the header: a later version may add to it.
            if protocol != PROTOCOL {
                return Err(invalid(index, format!("the output uses protocol {protocol}; this Teialo reads protocol {PROTOCOL}")));
            }
            let header: Header = serde_json::from_str(line).map_err(|e| invalid(index, e.to_string()))?;
            version = header.version;
            lines.next();
        }
        let mut records = Vec::new();
        for (index, line) in lines {
            let parsed: CommandRecord = serde_json::from_str(line).map_err(|e| invalid(index, e.to_string()))?;
            let mut provenance = Provenance::new(&self.id, self.layer, parsed.authority.unwrap_or(self.authority));
            provenance.locator = parsed.locator;
            provenance.source_version = parsed.source_version;
            provenance.rationale = parsed.rationale;
            records.push(Record { claim: parsed.claim, provenance });
        }
        let version = version.unwrap_or_else(|| format!("sha256:{}", hex_sha256(stdout.as_bytes())));
        Ok(Page { records, next_cursor: None, version: Some(version) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fetch(output: &str) -> Result<Page, SourceError> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("out"), output).unwrap();
        let command = vec!["cat".into(), "out".into()];
        CommandSource { id: "catalog".into(), layer: Layer::Central, command, cwd: dir.path().into(), authority: Authority::Observed }.fetch(None)
    }

    const RECORD: &str = r#"{"claim":{"subject":"a","predicate":"onto:label","object":{"literal":"A"}}}"#;

    #[test]
    fn a_header_is_optional_and_gives_the_version() {
        let plain = fetch(RECORD).unwrap();
        assert!(plain.version.unwrap().starts_with("sha256:"));
        let page = fetch(&format!("{{\"protocol\":1,\"version\":\"rev-7\"}}\n\n{RECORD}\n")).unwrap();
        assert_eq!((page.records, page.version.as_deref()), (plain.records, Some("rev-7")));
    }

    #[test]
    fn a_newer_protocol_or_a_bad_line_is_refused() {
        let newer = fetch(&format!("{{\"protocol\":2,\"new\":true}}\n{RECORD}")).unwrap_err().to_string();
        assert!(newer.contains("uses protocol 2; this Teialo reads protocol 1"), "{newer}");
        let late = fetch(&format!("{RECORD}\n{{\"protocol\":1}}")).unwrap_err().to_string();
        assert!(late.contains("line 2"), "{late}");
        let identity = fetch(r#"{"claim":{"subject":"a","predicate":"p","object":{"literal":1}},"source_id":"repo"}"#).unwrap_err().to_string();
        assert!(identity.contains("source_id"), "{identity}");
    }
}
