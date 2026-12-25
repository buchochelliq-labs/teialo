//! Where in the code a fact was read, so that a person can check it and a later
//! change to those lines is noticed.
//!
//! Only the place is kept, never the code: a file, its lines, the commit and a
//! fingerprint of the text. The code itself is read again whenever it is shown.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use teialo_core::digest::hex_sha256;
use teialo_core::{Object, Record, vocab};
use teialo_store::Store;

use crate::pack::{self, ClaimDef};
use crate::proposals::ACCEPTED_FILE;
use crate::workspace::{Result, Workspace, WorkspaceError};

/// Copies of definitions kept elsewhere, such as the views of a data catalog,
/// one file each under a folder per system. Each person makes their own, with
/// their own access: the folder is machine-local and never committed.
pub const DEFINITIONS: &str = ".teialo/definitions";

/// A fact cites the lines that say it, not a whole file.
const MAX_LINES: usize = 80;
/// Lines shown on either side of those that changed.
const AROUND: usize = 3;
const MAX_FILE: u64 = 2_000_000;
pub(crate) const MAX_PLACES: usize = 5;

/// How the code supports a fact.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline, description = "Do the lines say it, or did you work it out?")]
pub enum Basis {
    // The variants have no doc comments: each would be sent to every agent.
    // The code says it, e.g. `WHERE status = 'paid'`.
    Stated,
    // The person was asked, or must be.
    #[default]
    WorkedOut,
}

/// The lines of code a fact was read from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
// Teialo adds fields of its own to what an agent sends: they are in no schema.
#[schemars(inline, description = "", extend("additionalProperties" = true))]
pub struct Evidence {
    /// Relative to the folder of `teialo.toml`.
    pub file: String,
    /// `12` or `12-18`: only those that say it.
    pub lines: String,
    pub basis: Basis,
    /// Set by Teialo: the commit, if the file has no changes since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub commit: Option<String>,
    /// Set by Teialo: what the lines said, as a fingerprint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub fingerprint: Option<String>,
}

/// What became of the lines since they were cited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CodeState {
    Unchanged,
    /// The same text, on other lines.
    Moved,
    Changed,
    /// The file is gone or cannot be read.
    Missing,
    /// It is in a copy of a definition that this machine does not have.
    NoCopy,
}

/// Cited lines as they are now, for a person to read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Excerpt {
    pub file: String,
    /// Where the text is now, or was cited if it is gone.
    pub lines: String,
    pub first_line: usize,
    pub text: Vec<String>,
    pub state: CodeState,
    pub basis: Basis,
    pub commit: Option<String>,
}

fn invalid(message: impl Into<String>) -> WorkspaceError {
    WorkspaceError::Config(message.into())
}

fn parse_lines(lines: &str) -> Option<(usize, usize)> {
    let (from, to) = lines.split_once('-').unwrap_or((lines, lines));
    let (from, to) = (from.trim().parse().ok()?, to.trim().parse().ok()?);
    (1 <= from && from <= to).then_some((from, to))
}

fn lines_text(from: usize, count: usize) -> String {
    if count <= 1 { from.to_string() } else { format!("{from}-{}", from + count - 1) }
}

/// Of the text, whatever its line endings or trailing spaces.
fn fingerprint(lines: &[&str]) -> String {
    hex_sha256(lines.iter().map(|l| l.trim_end()).collect::<Vec<_>>().join("\n").as_bytes())[..16].to_string()
}

impl Evidence {
    /// `models/orders.sql:12-18`
    pub fn place(&self) -> String {
        format!("{}:{}", self.file, self.lines)
    }

    /// The file this names, if a fact may cite it: inside the workspace, and
    /// neither state nor a file that holds settings and secrets.
    fn path(&self, root: &Path) -> Result<PathBuf> {
        let refused = |why: &str| invalid(format!("`{}` cannot be cited: {why}", self.file));
        let path = Path::new(&self.file);
        if self.file.is_empty() || !path.components().all(|c| matches!(c, Component::Normal(_))) {
            return Err(refused("name a file inside the folder of teialo.toml, without `..`"));
        }
        let definition = path.starts_with(DEFINITIONS);
        let private = |name: &str| name == ".git" || name == ".teialo" || name.starts_with(".env");
        if !definition && path.components().any(|c| c.as_os_str().to_str().is_none_or(private)) {
            return Err(refused("it holds state or settings, not code"));
        }
        let full = root.join(path);
        // A link inside the workspace can point out of it.
        if let (Ok(real), Ok(root)) = (full.canonicalize(), root.canonicalize())
            && !real.starts_with(root)
        {
            return Err(refused("it is a link to a file outside the workspace"));
        }
        Ok(full)
    }

    fn read(&self, root: &Path) -> Result<Option<String>> {
        let path = self.path(root)?;
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() <= MAX_FILE => Ok(std::fs::read_to_string(&path).ok()),
            _ => Ok(None),
        }
    }

    /// Check that the lines exist, and record what they say and the commit.
    /// Gives the file's text.
    pub(crate) fn pin(&mut self, root: &Path) -> Result<String> {
        self.file = self.file.trim().replace('\\', "/");
        if let Some(rest) = self.file.strip_prefix("./") {
            self.file = rest.to_string();
        }
        let text = self.read(root)?.ok_or_else(|| invalid(format!("there is no text file `{}` to cite", self.file)))?;
        let all: Vec<&str> = text.lines().collect();
        let (from, to) = parse_lines(&self.lines).ok_or_else(|| invalid(format!("`{}` is not a line or a range such as 12-18", self.lines)))?;
        if to > all.len() {
            return Err(invalid(format!("`{}` has {} lines, so there is no line {to}", self.file, all.len())));
        }
        let cited = &all[from - 1..to];
        if cited.len() > MAX_LINES {
            return Err(invalid(format!("{} lines are too many to check; cite only the lines that say it, {MAX_LINES} at most", cited.len())));
        }
        if cited.iter().all(|l| l.trim().is_empty()) {
            return Err(invalid(format!("{} is blank", self.place())));
        }
        self.lines = lines_text(from, cited.len());
        self.fingerprint = Some(fingerprint(cited));
        self.commit = commit(root, &self.file);
        Ok(text)
    }

    /// Whether both were read from the same text of the same file.
    pub(crate) fn same_code(&self, other: &Evidence) -> bool {
        self.file == other.file && self.fingerprint == other.fingerprint
    }

    /// The cited lines as they are now.
    pub fn excerpt(&self, root: &Path) -> Excerpt {
        let (from, to) = parse_lines(&self.lines).unwrap_or((1, 1));
        // A pack is a file anyone may edit: read no more than could be cited.
        let count = (to - from + 1).min(MAX_LINES);
        let at = |first: usize, text: &[&str], state| Excerpt {
            file: self.file.clone(),
            lines: lines_text(first, if text.is_empty() { count } else { text.len() }),
            first_line: first,
            text: text.iter().map(|l| l.trim_end().to_string()).collect(),
            state,
            basis: self.basis,
            commit: self.commit.clone(),
        };
        let Ok(Some(text)) = self.read(root) else {
            let copy = Path::new(&self.file).starts_with(DEFINITIONS);
            return at(from, &[], if copy { CodeState::NoCopy } else { CodeState::Missing });
        };
        let all: Vec<&str> = text.lines().collect();
        let is = |lines: &[&str]| Some(fingerprint(lines)) == self.fingerprint;
        let here = all.get(from - 1..(from - 1 + count).min(all.len())).unwrap_or_default();
        if is(here) {
            return at(from, here, CodeState::Unchanged);
        }
        match all.windows(count).position(is) {
            Some(start) => at(start + 1, &all[start..start + count], CodeState::Moved),
            // What was there may also have moved: show the lines around it.
            None => {
                let (first, last) = (from.saturating_sub(AROUND).max(1), (from - 1 + count + AROUND).min(all.len()));
                let around = all.get(first - 1..last).unwrap_or_default();
                Excerpt { lines: self.lines.clone(), ..at(first, around, CodeState::Changed) }
            }
        }
    }
}

/// The commit `file` is at, unless it has changes that are not committed.
fn commit(root: &Path, file: &str) -> Option<String> {
    if Path::new(file).starts_with(DEFINITIONS) {
        return None;
    }
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null"])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .output()
            .ok()?;
        output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
    };
    git(&["ls-files", "--error-unmatch", "--", file])?;
    git(&["diff", "--quiet", "--no-ext-diff", "HEAD", "--", file])?;
    git(&["rev-parse", "HEAD"])
}

const SECRET_NAMES: &[&str] =
    &["password", "passwd", "pwd", "secret", "token", "api_key", "apikey", "access_key", "secret_key", "private_key", "credential", "credentials"];

/// Values that `text` assigns to names such as `password` or `api_key`.
fn assigned_secrets(text: &str) -> BTreeSet<&str> {
    let mut found = BTreeSet::new();
    for line in text.lines() {
        for (at, sign) in line.match_indices(['=', ':']) {
            let name = line[..at].trim_end_matches([':', ' ', '\t', '"', '\'', '`', '-']);
            let start = name.rfind(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')).map_or(0, |i| i + 1);
            let name = name[start..].to_lowercase().replace('-', "_");
            if !SECRET_NAMES.iter().any(|s| name == *s || name.ends_with(&format!("_{s}"))) {
                continue;
            }
            let value = line[at + sign.len()..].trim_start_matches(['=', '>', ' ', '\t']);
            let quote = value.chars().next().filter(|c| ['"', '\'', '`'].contains(c));
            let value = match quote {
                Some(quote) => value[1..].split(quote).next(),
                None => value.split([' ', '\t', ',', ';', ')', '&']).next(),
            }
            .unwrap_or_default();
            // `token = customer_token` names a column; a secret is quoted, or has a digit.
            if value.len() >= 6 && !value.contains(['{', '(', '$']) && (quote.is_some() || value.contains(|c: char| c.is_ascii_digit())) {
                found.insert(value);
            }
        }
    }
    found
}

/// Whether `text` holds what looks like a credential: a well-known form, one
/// given to a name such as `password`, or one that `code` gives to such a name.
pub fn holds_secret(text: &str, code: &str) -> bool {
    const FORMS: &[(&str, usize)] = &[
        ("AKIA", 20),
        ("ASIA", 20),
        ("ghp_", 30),
        ("gho_", 30),
        ("ghs_", 30),
        ("github_pat_", 30),
        ("glpat-", 20),
        ("dapi", 32),
        ("dkea", 32),
        ("sk-", 20),
        ("sk_live_", 20),
        ("xoxb-", 20),
        ("xoxp-", 20),
        ("AIza", 35),
        ("eyJ", 40),
    ];
    let words = || text.split(|c: char| c.is_whitespace() || ['"', '\'', '`', ',', ';', '=', '(', ')'].contains(&c));
    text.contains("-----BEGIN ")
        || words().any(|w| FORMS.iter().any(|(start, len)| w.len() >= *len && w.starts_with(start) && w.contains(|c: char| c.is_ascii_digit())))
        || !assigned_secrets(text).is_empty()
        || assigned_secrets(code).iter().any(|secret| text.contains(secret))
}

/// A recorded fact that cites code, and what became of that code.
#[derive(Clone, Debug, Serialize)]
pub struct Cited {
    /// The proposal it was accepted from; [`confirm`] takes it.
    pub id: Option<String>,
    pub subject: String,
    pub predicate: String,
    pub object: Object,
    pub by: Option<String>,
    pub code: Vec<Excerpt>,
}

impl Cited {
    /// Whether a person should look at it again.
    pub fn needs_a_look(&self) -> bool {
        self.code.iter().any(|c| matches!(c.state, CodeState::Changed | CodeState::Missing))
    }
}

/// The facts of the workspace's own pack that cite code. With one reader's
/// store, only those it holds: it has only what they may see.
pub fn cited(workspace: &Workspace, reader: Option<&dyn Store>) -> Result<Vec<Cited>> {
    // A graph over other sources than a pack has none.
    let Ok((source, dir)) = workspace.proposal_target() else { return Ok(Vec::new()) };
    let source = &source.id;
    let claims: Vec<(String, ClaimDef)> =
        pack::read_files(&dir)?.into_iter().flat_map(|(name, file)| file.claims.into_iter().map(move |c| (name.clone(), c))).collect();
    // A fact in the same words may be open where this one is restricted, so the
    // words are not enough: it has to be the record made from this claim.
    let same = |a: &(String, ClaimDef), b: &(String, ClaimDef)| {
        a.0 == b.0 && a.1.anchor() == b.1.anchor() && a.1.predicate == b.1.predicate && a.1.object == b.1.object
    };
    let mut cited = Vec::new();
    for named in claims.iter().filter(|(_, c)| !c.evidence.is_empty()) {
        let (name, claim) = named;
        let locator = format!("{name}#{}", claim.anchor());
        let is = |r: &Record| {
            let at = r.provenance.locator.as_deref().and_then(|l| l.strip_prefix(&locator));
            r.provenance.source_id == *source
                && at.is_some_and(|rest| rest.is_empty() || rest.starts_with(" (from "))
                && r.claim.predicate == claim.predicate
                && r.claim.object == claim.object
        };
        if let Some(store) = reader {
            let held = store.records_about(&claim.subject)?.iter().filter(|r| is(r)).count();
            // Written by hand, two can differ in scope alone, which a reader's store
            // does not tell: if it lacks one, it is taken to be the restricted one.
            let written = claims.iter().filter(|other| same(named, other)).count();
            if held == 0 || (held < written && claim.qualifiers.contains_key(vocab::SCOPE)) {
                continue;
            }
        }
        let claim = claim.clone();
        cited.push(Cited {
            code: claim.evidence.iter().map(|e| e.excerpt(&workspace.root)).collect(),
            id: claim.proposal,
            subject: claim.subject,
            predicate: claim.predicate,
            object: claim.object,
            by: claim.attributed_to,
        });
    }
    cited.sort_by_key(|c| c.code.first().map(|e| (e.file.clone(), e.first_line)));
    Ok(cited)
}

/// A person looked at the code again and the fact still holds: cite it as it is
/// now. `lines` says where it is, if not on the lines it was on. Gives the pack
/// file it changed.
pub fn confirm(workspace: &Workspace, id: &str, by: &str, lines: Option<&str>) -> Result<PathBuf> {
    if by.trim().is_empty() {
        return Err(invalid("confirming a fact must name the person"));
    }
    let (_, dir) = workspace.proposal_target()?;
    let path = dir.join(ACCEPTED_FILE);
    let mut file = pack::read_file(&path)?;
    let known = |c: &&mut ClaimDef| c.proposal.as_deref() == Some(id) && !c.evidence.is_empty();
    let claim = file.claims.iter_mut().find(known).ok_or_else(|| invalid(format!("no fact in {ACCEPTED_FILE} was accepted from `{id}` and cites code")))?;
    let mut changed = 0;
    for evidence in &mut claim.evidence {
        let now = evidence.excerpt(&workspace.root);
        match now.state {
            CodeState::Unchanged | CodeState::NoCopy => continue,
            CodeState::Missing => {
                return Err(invalid(format!("`{}` is gone. If the fact still holds, have it read again from where the code is now", evidence.file)));
            }
            CodeState::Moved => evidence.lines = now.lines,
            CodeState::Changed => {
                changed += 1;
                if let Some(lines) = lines {
                    evidence.lines = lines.to_string();
                }
            }
        }
        evidence.pin(&workspace.root)?;
    }
    if lines.is_some() && changed != 1 {
        return Err(invalid(format!("lines can be given when one place in the code changed; here it is {changed}")));
    }
    claim.attributed_to = Some(by.trim().to_string());
    claim.accepted_at = Some(workspace.now());
    pack::write_file(&path, crate::proposals::ABOUT, &file)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(file: &str, lines: &str) -> Evidence {
        Evidence { file: file.into(), lines: lines.into(), ..Default::default() }
    }

    #[test]
    fn lines_that_are_not_there_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.sql"), "select 1\n\nfrom t\n").unwrap();
        std::fs::write(dir.path().join(".env"), "A=1\n").unwrap();
        let error = |file: &str, lines: &str| at(file, lines).pin(dir.path()).unwrap_err().to_string();
        assert!(error("b.sql", "1").contains("there is no text file `b.sql`"));
        assert!(error("a.sql", "2-9").contains("has 3 lines, so there is no line 9"));
        assert!(error("a.sql", "2").contains("blank"));
        for lines in ["0", "3-1", "x", ""] {
            assert!(error("a.sql", lines).contains("is not a line"), "{lines}");
        }
        for file in ["../a.sql", "/etc/passwd", ".env", ".git/config", ".teialo/store.db", ""] {
            assert!(error(file, "1").contains("cannot be cited"), "{file}");
        }
        let mut good = at("./a.sql", "1 - 3");
        good.pin(dir.path()).unwrap();
        assert_eq!((good.place().as_str(), good.commit), ("a.sql:1-3", None));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_workspace_is_refused() {
        let (dir, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(other.path().join("private.sql"), "select 1\n").unwrap();
        std::os::unix::fs::symlink(other.path().join("private.sql"), dir.path().join("a.sql")).unwrap();
        assert!(at("a.sql", "1").pin(dir.path()).unwrap_err().to_string().contains("outside the workspace"));
        assert_eq!(at("a.sql", "1").excerpt(dir.path()).text, Vec::<String>::new());
    }

    #[test]
    fn code_that_moves_is_found_and_code_that_changes_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let write = |text: &str| std::fs::write(dir.path().join("a.sql"), text).unwrap();
        write("select *\nfrom t\nwhere paid\n");
        let mut e = at("a.sql", "2-3");
        e.pin(dir.path()).unwrap();
        let now = || {
            let now = e.excerpt(dir.path());
            (now.state, now.lines, now.text.join("|"))
        };
        assert_eq!(now(), (CodeState::Unchanged, "2-3".into(), "from t|where paid".into()));
        write("-- a comment\nselect *\r\nfrom t  \r\nwhere paid\r\n");
        assert_eq!(now(), (CodeState::Moved, "3-4".into(), "from t|where paid".into()));
        write("select *\nfrom t\nwhere paid or due\n");
        assert_eq!(now(), (CodeState::Changed, "2-3".into(), "select *|from t|where paid or due".into()));
        write("x\n");
        assert_eq!(now().0, CodeState::Changed);
        std::fs::remove_file(dir.path().join("a.sql")).unwrap();
        assert_eq!(now().0, CodeState::Missing);
        assert_eq!(at(".teialo/definitions/uc/a.b.c.sql", "1").excerpt(dir.path()).state, CodeState::NoCopy);
    }

    #[test]
    fn secrets_are_recognised_and_ordinary_sql_is_not() {
        let code = "conn = connect(host='db', password='hunter-two')\nDB_TOKEN: abc123def\nwhere token = customer_token and token_type = 'refresh_token'\n";
        assert!(holds_secret("The job signs in with hunter-two", code));
        assert!(holds_secret("uses abc123def", code));
        assert!(!holds_secret("Rows with a refresh_token are left out; customer_token joins them", code));
        for text in ["password: s3cretvalue", "key AKIAABCDEFGHIJKLMNO1", "-----BEGIN PRIVATE KEY-----", "api-key = \"longenough\""] {
            assert!(holds_secret(text, ""), "{text}");
        }
        for text in ["one row per token", "The password is never stored", "status = 'paid'", "task: skip refunds", "secret: {{ env_var('KEY') }}"] {
            assert!(!holds_secret(text, ""), "{text}");
        }
    }
}
