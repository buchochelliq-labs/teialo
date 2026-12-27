//! `teialo init --agents`: one command connects coding agents, and `teialo sync`
//! keeps each person's digest fresh.

#![cfg(feature = "cli")]

use std::path::Path;
use std::process::Command;

fn teialo(root: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_teialo")).arg("--root").arg(root).args(args).output().unwrap();
    assert!(out.status.success(), "teialo {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn read(root: &Path, path: &str) -> String {
    std::fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[test]
fn init_connects_every_agent_and_sync_writes_the_digest() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // An existing MCP config and agent notes are kept.
    std::fs::write(root.join(".mcp.json"), r#"{"mcpServers": {"github": {"command": "gh-mcp"}}}"#).unwrap();
    std::fs::write(root.join("AGENTS.md"), "# Agents\n\nRun the tests before pushing.\n").unwrap();

    teialo(root, &["init", "--agents", "claude-code,copilot,generic"]);

    let mcp: serde_json::Value = serde_json::from_str(&read(root, ".mcp.json")).unwrap();
    assert_eq!(mcp["mcpServers"]["github"]["command"], "gh-mcp", "existing servers are kept");
    assert_eq!(mcp["mcpServers"]["teialo"]["args"], serde_json::json!(["mcp"]));
    assert!(read(root, ".claude/skills/ontology-grounding/SKILL.md").starts_with("---\nname: ontology-grounding"));
    assert!(read(root, "CLAUDE.md").contains("@.teialo/context.md"));
    let vscode: serde_json::Value = serde_json::from_str(&read(root, ".vscode/mcp.json")).unwrap();
    assert_eq!(vscode["servers"]["teialo"]["type"], "stdio");
    assert!(read(root, ".github/agents/ontology-modelling.agent.md").contains("ontology-grounding"));
    assert!(read(root, ".github/copilot-instructions.md").contains(".teialo/context.md"));
    let agents = read(root, "AGENTS.md");
    assert!(agents.starts_with("# Agents\n\nRun the tests before pushing.") && agents.contains("MCP server (stdio): `teialo mcp`."), "{agents}");
    assert!(read(root, "teialo.toml").contains("[context]\npath = \".teialo/context.md\""));

    // Re-running replaces teialo's sections instead of adding more.
    teialo(root, &["init", "--agents", "generic,claude-code"]);
    assert_eq!(read(root, "AGENTS.md").matches("teialo:begin").count(), 1);
    assert_eq!(read(root, "CLAUDE.md").matches("teialo:begin").count(), 1);
    assert_eq!(read(root, "teialo.toml").matches("[context]").count(), 1);

    // A team fact, then sync: the digest appears where the agents look.
    std::fs::write(
        root.join(".ontology/concepts.yaml"),
        "entities:\n  - id: concept:customer\n    type: BusinessConcept\n    label: Customer\n    definition: Someone with a paid order.\n",
    )
    .unwrap();
    let synced = teialo(root, &["sync"]);
    assert!(synced.contains("wrote   digest"), "{synced}");
    assert!(read(root, ".teialo/context.md").contains("Someone with a paid order."));
    assert!(read(root, ".gitignore").contains(".teialo/"), "the digest is per person and never committed");
}

/// The extension point, with OpenDataSuite's real extension (#6).
#[test]
fn an_extension_adds_its_server_skill_and_instructions() {
    let extension = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/opendatasuite/agents.toml");
    if !extension.exists() {
        // Built from the published package, which has no examples.
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    teialo(root, &["init", "--agents", "claude-code,copilot,generic", "--extension", extension.to_str().unwrap()]);

    let check = || {
        let mcp: serde_json::Value = serde_json::from_str(&read(root, ".mcp.json")).unwrap();
        assert_eq!(mcp["mcpServers"]["teialo"]["command"], "teialo");
        assert_eq!(mcp["mcpServers"]["ods"], serde_json::json!({ "command": "ods", "args": ["mcp"] }));
        let vscode: serde_json::Value = serde_json::from_str(&read(root, ".vscode/mcp.json")).unwrap();
        assert_eq!(vscode["servers"]["ods"]["type"], "stdio");
        assert!(read(root, ".github/agents/ontology-modelling.agent.md").contains("tools: ['teialo/*', 'ods/*']"));
        for dir in [".claude", ".github"] {
            assert!(read(root, &format!("{dir}/skills/opendatasuite/SKILL.md")).contains("ods_describe_entity"));
        }
        for file in ["CLAUDE.md", ".github/copilot-instructions.md", "AGENTS.md"] {
            let text = read(root, file);
            assert_eq!(text.matches("## dbt project structure").count(), 1, "{file}: {text}");
            assert_eq!(text.matches("## Team ontology").count(), 1, "{file}: {text}");
        }
        // The only place a generic agent learns how to start the server (Codex review of #41).
        assert_eq!(read(root, "AGENTS.md").matches("`ods mcp`").count(), 1, "{}", read(root, "AGENTS.md"));
    };
    check();
    // Run again, with the extension or without, nothing is doubled or lost.
    teialo(root, &["init", "--agents", "claude-code,copilot,generic", "--extension", extension.to_str().unwrap()]);
    check();
    teialo(root, &["init", "--agents", "claude-code,copilot,generic"]);
    check();
}

#[test]
fn a_bad_extension_is_refused_before_anything_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    let file = dir.path().join("extension.toml");
    for (text, message) in [
        ("name = \"../up\"\ninstructions = \"\"", "must be lowercase"),
        ("name = \"steno\"\ninstructions = \"\"", "cannot replace"),
        ("name = \"x\"\ninstructions = \"\"\n[mcp_servers.teialo]\ncommand = \"other\"", "cannot replace"),
        ("name = \"x\"\ninstructions = \"<!-- teialo:end -->\"", "section markers"),
        ("name = \"x\"\ninstructions = \"\"\nskill = \"missing.md\"", "missing.md"),
        ("name = \"x\"\ninstructions = \"\"\nhooks = 1", "hooks"),
    ] {
        std::fs::write(&file, text).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_teialo"))
            .arg("--root")
            .arg(&root)
            .args(["init", "--agents", "claude-code", "--extension"])
            .arg(&file)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && error.contains(message), "{text}: {error}");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0, "{text}");
    }
}

/// Codex review: a `[context]` table spelled differently is still the table.
#[test]
fn an_existing_context_table_is_recognised_however_it_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    teialo(root, &["init"]);
    let text = read(root, "teialo.toml").replace("[context]", "[ context ] # agent digest");
    std::fs::write(root.join("teialo.toml"), text).unwrap();
    teialo(root, &["init", "--agents", "generic"]);
    let text = read(root, "teialo.toml");
    assert_eq!(text.matches("context ]").count() + text.matches("[context]").count(), 1, "{text}");
    teialo(root, &["status"]);
}

/// Codex review: agents are pointed at the digest path the workspace
/// configures, which is where `teialo sync` writes it.
#[test]
fn agents_are_pointed_at_the_configured_digest() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    teialo(root, &["init"]);
    let text = read(root, "teialo.toml").replace("path = \".teialo/context.md\"", "path = \"docs/team-context.md\"");
    std::fs::write(root.join("teialo.toml"), text).unwrap();
    teialo(root, &["init", "--agents", "claude-code,copilot,generic"]);
    assert!(read(root, "CLAUDE.md").contains("@docs/team-context.md"));
    for file in ["CLAUDE.md", ".github/copilot-instructions.md", "AGENTS.md"] {
        let text = read(root, file);
        assert!(text.contains("`docs/team-context.md`") && !text.contains(".teialo/context.md"), "{file}: {text}");
    }
    assert!(teialo(root, &["sync"]).contains("docs/team-context.md"));
    assert!(root.join("docs/team-context.md").exists());
}

#[test]
fn init_on_an_existing_workspace_needs_agents() {
    let dir = tempfile::tempdir().unwrap();
    teialo(dir.path(), &["init"]);
    let out = Command::new(env!("CARGO_BIN_EXE_teialo")).arg("--root").arg(dir.path()).arg("init").output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("pass --agents"));
}

/// Two packs of one repository: the glossary's vocabulary beside the models'.
#[test]
fn init_adopts_several_central_packs() {
    let dir = tempfile::tempdir().unwrap();
    let (root, central) = (dir.path().join("workspace"), dir.path().join("central"));
    std::fs::create_dir_all(&root).unwrap();
    let packs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs");
    for pack in ["data-modelling", "catalog-glossary"] {
        let to = central.join("packs").join(pack);
        std::fs::create_dir_all(&to).unwrap();
        for file in std::fs::read_dir(packs.join(pack)).unwrap().map(|e| e.unwrap().path()) {
            std::fs::copy(&file, to.join(file.file_name().unwrap())).unwrap();
        }
    }
    for args in [&["init", "-qb", "main"][..], &["add", "."], &["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-qm", "packs"]] {
        assert!(Command::new("git").arg("-C").arg(&central).args(args).status().unwrap().success());
    }
    let url = central.to_str().unwrap();
    let both = ["--central-path", "packs/data-modelling", "--central-path", "packs/catalog-glossary/"];
    teialo(&root, &[&["init", "--central", url][..], &both].concat());
    assert!(read(&root, "teialo.toml").contains("priority = [\"repo\", \"central\", \"catalog-glossary\"]"));
    let synced = teialo(&root, &["sync"]);
    assert!(synced.contains("synced  central") && synced.contains("synced  catalog-glossary"), "{synced}");
    teialo(&root, &["sync", "--locked"]);
    assert!(teialo(&root, &["search", "glossary"]).contains("Glossary"));

    // A folder's name can hold what a source's id cannot.
    let dotted = dir.path().join("dotted");
    std::fs::create_dir_all(&dotted).unwrap();
    teialo(&dotted, &["init", "--central", url, "--central-path", "packs/data-modelling", "--central-path", "packs/Büro business.glossary"]);
    assert!(read(&dotted, "teialo.toml").contains("path = \"packs/Büro business.glossary\""));
    assert!(read(&dotted, "teialo.toml").contains("id = \"B-ro-business-glossary\""));
    teialo(&dotted, &["status"]);

    // Without the option, as before; and two that would share a name are refused.
    let (one, same) = (dir.path().join("one"), dir.path().join("same"));
    for root in [&one, &same] {
        std::fs::create_dir_all(root).unwrap();
    }
    teialo(&one, &["init", "--central", url]);
    let config = read(&one, "teialo.toml");
    assert!(config.contains("priority = [\"repo\", \"central\"]") && config.contains("path = \"packs/data-modelling\""), "{config}");
    let args = ["init", "--central", url, "--central-path", "a/x", "--central-path", "b/x", "--central-path", "c/x"];
    let out = Command::new(env!("CARGO_BIN_EXE_teialo")).arg("--root").arg(&same).args(args).output().unwrap();
    assert!(!out.status.success() && !same.join("teialo.toml").exists());
}
