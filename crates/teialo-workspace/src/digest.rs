//! A compact Markdown digest of the team's agreed context, for agents.
//!
//! MCP tools only help when the agent thinks to call them. The digest puts the
//! facts most often needed in front of it: open known issues, concepts,
//! standards and decisions, the team's facts about models, and open conflicts,
//! each with its source and authority. Fixed known issues are left out unless
//! asked for. Facts that only a source of structure asserts are left out (agents read
//! those through the tool that serves it); a conflict with them is kept. The digest has a size
//! budget; what does not fit is counted, and the agent is pointed to the tools.
//!
//! The index style (#58) is a compressed map instead: each key entity on one
//! line with its id, the open known issues, the rules, and the unresolved
//! conflicts, with pointers to the tools for detail. Context that is always
//! present gets used, but too much of it hurts, so the index stays small (2 KB
//! by default). Given the question to be answered, the entities it names are
//! expanded in full after the index.

use std::collections::BTreeSet;

use teialo_core::{Conflict, ConflictStatus, EntityView, Object, Property, Value, vocab};
use teialo_store::{ProposalStatus, Store};

use crate::behaviours::{Behaviours, Place};
use crate::feedback::Marks;
use crate::issues::{self, Scope};
use crate::meanings::Meanings;
use crate::proposals;
use crate::workspace::{Result, Workspace};

#[derive(Clone, Debug)]
pub struct DigestOptions {
    /// Longest digest in characters (about four per token). For an index with
    /// expansion, the index alone; the expansion has [`EXPANSION_MAX_CHARS`].
    pub max_chars: usize,
    /// List fixed known issues too, not only open ones.
    pub fixed_issues: bool,
    pub style: DigestStyle,
    /// The question the digest is for: with the index style, the entities it
    /// names are listed in full after the index.
    pub expand_for: Option<String>,
}

impl Default for DigestOptions {
    fn default() -> Self {
        Self { max_chars: FULL_MAX_CHARS, fixed_issues: false, style: DigestStyle::Full, expand_for: None }
    }
}

impl DigestOptions {
    /// The index style with its default budget.
    pub fn index() -> Self {
        Self { max_chars: INDEX_MAX_CHARS, style: DigestStyle::Index, ..Self::default() }
    }
}

/// The full digest's default budget.
pub const FULL_MAX_CHARS: usize = 16_000;
/// The index's default budget: about 500 tokens.
pub const INDEX_MAX_CHARS: usize = 2_000;
/// The budget for the entities a question names, after the index.
pub const EXPANSION_MAX_CHARS: usize = 6_000;

/// How much the digest says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DigestStyle {
    /// Every team fact, by section, up to the budget.
    #[default]
    Full,
    /// One line per key entity, with pointers to the tools for detail.
    Index,
}

/// The section an entity is listed in, if it is listed: schema entries are
/// not, and what has a lifecycle is listed by `issues`, which leaves out the
/// closed ones.
fn place_of(behaviours: &Behaviours, view: &EntityView) -> Option<Place> {
    let types = view.entities(vocab::TYPE);
    if crate::behaviours::is_schema_entry(view) || behaviours.has_lifecycle(&types) {
        return None;
    }
    Some(behaviours.place(&view.id, &types, false))
}

fn snake<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

fn object(object: &Object) -> String {
    match object {
        Object::Entity(id) => format!("`{id}`"),
        Object::Literal(serde_json::Value::String(s)) => s.clone(),
        Object::Literal(other) => other.to_string(),
    }
}

fn cite(value: &Value) -> String {
    let sources: Vec<String> = value.sources.iter().map(|p| format!("{}, {}", p.source_id, snake(&p.authority))).collect();
    format!("_({})_", sources.join("; "))
}

fn qualifiers(value: &Value) -> String {
    if value.qualifiers.is_empty() {
        return String::new();
    }
    let parts: Vec<String> =
        value.qualifiers.iter().map(|(k, v)| format!("{k}: {}", v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))).collect();
    format!(" ({})", parts.join(", "))
}

struct Renderer<'a> {
    /// Sources whose facts the digest shows: everything but structure and background.
    team: &'a BTreeSet<String>,
    marks: &'a Marks,
}

impl Renderer<'_> {
    fn is_team(&self, value: &Value) -> bool {
        value.sources.iter().any(|p| self.team.contains(&p.source_id))
    }

    fn worth_listing(&self, view: &EntityView) -> bool {
        view.properties.iter().any(|p| {
            p.values.iter().any(|v| self.is_team(v))
                || !p.pending.is_empty()
                || p.conflict.as_ref().is_some_and(|c| c.candidates.iter().any(|v| self.is_team(v)))
        })
    }

    fn conflict(&self, id: &str, property: &Property, conflict: &Conflict) -> String {
        let candidates: Vec<String> = conflict
            .candidates
            .iter()
            .map(|v| {
                let text = object(&v.object);
                format!("\"{text}\" {}{}{}", cite(v), crate::compact::instruction_marker(&text), self.marks.text(id, &property.predicate, v))
            })
            .collect();
        let status = match &conflict.status {
            ConflictStatus::ResolvedByPriority { selected_source } => format!("settled by source priority in favour of {selected_source}"),
            ConflictStatus::Unresolved => "UNRESOLVED: ask the user".to_string(),
        };
        let predicate = property.predicate.strip_prefix("onto:").unwrap_or(&property.predicate);
        format!("  - ⚠ sources disagree on {predicate}: {} ({status})\n", candidates.join(" vs "))
    }

    fn entity(&self, view: &EntityView, meanings: &Meanings) -> String {
        let label = view.text(vocab::LABEL);
        let mut out = match label {
            Some(label) if label != view.id => format!("- **{label}** `{}`", view.id),
            _ => format!("- `{}`", view.id),
        };
        if let Some(definition) = view.property(vocab::DEFINITION).and_then(|p| p.values.first()) {
            let text = object(&definition.object);
            out.push_str(&format!(
                ": {text} {}{}{}",
                cite(definition),
                crate::compact::instruction_marker(&text),
                self.marks.text(&view.id, vocab::DEFINITION, definition)
            ));
        }
        out.push('\n');
        if let Some(note) = meanings.note(&view.id) {
            out.push_str(&format!("  - {note}\n"));
        }
        let aliases: Vec<String> = view.property(vocab::ALIAS).map(|p| p.values.iter().map(|v| object(&v.object)).collect()).unwrap_or_default();
        if !aliases.is_empty() {
            out.push_str(&format!("  - also called: {}\n", aliases.join(", ")));
        }
        for property in &view.properties {
            let predicate = property.predicate.strip_prefix("onto:").unwrap_or(&property.predicate);
            if let Some(conflict) = &property.conflict {
                out.push_str(&self.conflict(&view.id, property, conflict));
            }
            // Proposals are listed for every predicate, including those shown in the header line.
            for value in &property.pending {
                let text = object(&value.object);
                out.push_str(&format!("  - pending proposal, not a fact: {predicate} = {text}{}\n", crate::compact::instruction_marker(&text)));
            }
            if [vocab::LABEL, vocab::DEFINITION, vocab::ALIAS, vocab::HIDDEN_ALIAS, vocab::TYPE].contains(&property.predicate.as_str()) {
                continue;
            }
            for value in property.values.iter().filter(|v| self.is_team(v)) {
                let arrow = if value.object.entity().is_some() { " →" } else { ":" };
                let text = object(&value.object);
                let marker = crate::compact::instruction_marker(&text);
                let mark = self.marks.text(&view.id, &property.predicate, value);
                out.push_str(&format!("  - {predicate}{arrow} {text}{} {}{marker}{mark}\n", qualifiers(value), cite(value)));
            }
        }
        out
    }
}

/// Render the digest for `workspace` from `store`.
pub fn render(workspace: &Workspace, store: &dyn Store, options: &DigestOptions) -> Result<String> {
    if options.style == DigestStyle::Index {
        return render_index(workspace, store, options);
    }
    let sources = store.sources()?;
    let team = crate::compact::team_sources(workspace, store)?;
    let schema = workspace.schema(store)?;
    let now = workspace.now();
    let resolver = workspace.resolver(Some(now.clone()));
    let renderer = Renderer { team: &team, marks: &Marks::load(workspace) };
    let behaviours = Behaviours::load(workspace, store)?;

    let meanings = Meanings::load(workspace, store, &behaviours, &now)?;

    let mut entries: Vec<(Place, String)> = Vec::new();
    let scope = if options.fixed_issues { Scope::All } else { Scope::Current(now) };
    for issue in issues::known_issues(workspace, store, None, &scope)? {
        entries.push((issue.place, format!("- {}\n", issue.line)));
    }
    for subject in store.subjects()? {
        let mut records = store.records_about(&subject)?;
        records.extend(proposals::pending_records(store, &subject)?);
        let view = crate::sharing::own_values(resolver.resolve_entity(&subject, &records, &schema));
        let Some(section) = place_of(&behaviours, &view) else { continue };
        if renderer.worth_listing(&view) {
            entries.push((section, renderer.entity(&view, &meanings)));
        }
    }
    entries.sort_by_key(|(section, _)| behaviours.digest_rank(*section));

    let mut out = String::from(
        "# Team context\n\nThe team's agreed facts from the ontology, each with its source and authority \
         (reviewed and declared are agreed; observed is read from an artifact; inferred is a guess). \
         Structure that another tool serves is not repeated here: ask that tool. \
         For anything missing, use the ontology tools.\n\nSources: ",
    );
    let listed: Vec<String> =
        sources.iter().map(|s| format!("{} ({}, {})", s.source_id, snake(&s.layer), s.version.as_deref().unwrap_or("unversioned"))).collect();
    out.push_str(&listed.join("; "));
    out.push('\n');
    let pending = store.proposals(Some(ProposalStatus::Pending))?.len();
    if pending > 0 {
        out.push_str(&format!("\n{pending} proposal(s) await review; they are not facts.\n"));
    }

    let mut omitted = 0;
    let mut current = None;
    for (section, text) in &entries {
        let heading = if current != Some(*section) { format!("\n## {}\n\n", behaviours.title(*section)) } else { String::new() };
        if out.len() + heading.len() + text.len() > options.max_chars {
            omitted += 1;
            continue;
        }
        out.push_str(&heading);
        out.push_str(text);
        current = Some(*section);
    }
    if omitted > 0 {
        out.push_str(&format!("\n_{omitted} more entities did not fit; use `ontology_search` and `ontology_entity` for them._\n"));
    }
    Ok(out)
}

/// `text` cut to `max` characters, with an ellipsis when cut.
fn clip(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        return text;
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// The short name agents and people use for an id: `fct_mrr` for
/// `model.acme.fct_mrr`, `mrr` for `concept:mrr`.
fn short_name(id: &str) -> &str {
    if let Some(name) = crate::compact::address_name(id) {
        return name;
    }
    let id = vocab::whole(id).unwrap_or(id);
    id.rsplit(['.', ':']).next().unwrap_or(id)
}

/// Whether `text` (lowercase) names `name` as a whole word.
fn names(text: &str, name: &str) -> bool {
    let name = name.to_lowercase();
    if name.chars().count() < 3 {
        return false;
    }
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    text.match_indices(&name).any(|(at, _)| {
        // A plain plural counts: "customers" names "customer".
        let rest = &text[at + name.len()..];
        let rest = rest.strip_prefix("es").or_else(|| rest.strip_prefix('s')).filter(|r| !word(r.chars().next())).unwrap_or(rest);
        !word(text[..at].chars().next_back()) && !word(rest.chars().next())
    })
}

/// The labels, aliases and short id an entity goes by.
fn names_of(view: &EntityView) -> Vec<String> {
    let mut out = vec![short_name(&view.id).to_string()];
    out.extend(view.text(vocab::LABEL).map(str::to_string));
    if let Some(aliases) = view.property(vocab::ALIAS) {
        out.extend(aliases.values.iter().map(|v| object(&v.object)));
    }
    out
}

/// One index line: label, id and the start of the definition.
fn index_line(view: &EntityView, meanings: &Meanings, definition_chars: usize) -> String {
    let mut out = match view.text(vocab::LABEL) {
        // A label that only repeats the id (`fct_mrr`) is left out.
        Some(label) if label != view.id && label != short_name(&view.id) => format!("- **{label}** `{}`", view.id),
        _ => format!("- `{}`", view.id),
    };
    if let Some(definition) = view.property(vocab::DEFINITION).and_then(|p| p.values.first()).filter(|_| definition_chars > 0) {
        let text = object(&definition.object);
        out.push_str(&format!(": {}{}", clip(&text, definition_chars), crate::compact::instruction_marker(&text)));
    }
    let aliases: Vec<String> = view.property(vocab::ALIAS).map(|p| p.values.iter().take(3).map(|v| object(&v.object)).collect()).unwrap_or_default();
    if !aliases.is_empty() {
        out.push_str(&format!(" (also: {})", aliases.join(", ")));
    }
    if let Some(note) = meanings.note(&view.id) {
        out.push_str(&format!(" [{note}]"));
    }
    out.push('\n');
    out
}

/// Unresolved conflicts on `view`, one line each.
fn conflict_lines(view: &EntityView) -> Vec<String> {
    view.properties
        .iter()
        .filter_map(|property| {
            let conflict = property.conflict.as_ref().filter(|c| matches!(c.status, ConflictStatus::Unresolved))?;
            let predicate = property.predicate.strip_prefix("onto:").unwrap_or(&property.predicate);
            let candidates: Vec<String> = conflict
                .candidates
                .iter()
                .map(|v| {
                    let text = object(&v.object);
                    format!("\"{}\" {}{}", clip(&text, 70), cite(v), crate::compact::instruction_marker(&text))
                })
                .collect();
            Some(format!("- `{}` {predicate}: {}\n", view.id, candidates.join(" vs ")))
        })
        .collect()
}

/// The index's sections, in order: what is open, what the user must settle,
/// what always applies, then the other sections as the packs order them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum IndexSection {
    Open(usize),
    Conflicts,
    Rules(usize),
    Listed(usize),
}

impl IndexSection {
    fn title(self, behaviours: &Behaviours) -> String {
        let lower = |at: usize| {
            let mut title = behaviours.title(Place::Section(at)).chars();
            title.next().map(|first| first.to_lowercase().chain(title).collect::<String>()).unwrap_or_default()
        };
        match self {
            IndexSection::Open(at) => format!("Open {}", lower(at)),
            IndexSection::Conflicts => "Unresolved conflicts: ask the user which holds".to_string(),
            IndexSection::Rules(at) => format!("Rules: {}", lower(at)),
            IndexSection::Listed(at) => behaviours.title(Place::Section(at)).to_string(),
        }
    }
}

/// Definition lengths for rules (what is always on), the first of the other
/// sections (a data-modelling pack's concepts) and the sections after it (its
/// assets), longest first; the last leaves all but the rules' definitions out.
const INDEX_WIDTHS: [(usize, usize, usize); 3] = [(140, 90, 70), (100, 50, 40), (80, 0, 0)];

/// The index with definitions cut to `widths`, and how many lines did not fit.
fn index_text(
    (behaviours, meanings): (&Behaviours, &Meanings),
    issues: &[issues::KnownIssue],
    views: &[(Place, EntityView)],
    pending: usize,
    (rules, concepts, assets): (usize, usize, usize),
    max_chars: usize,
) -> (String, usize) {
    let mut entries: Vec<(IndexSection, String)> = Vec::new();
    let first_listed = behaviours.sections().iter().position(|s| !s.parts && s.always_on.is_none() && s.lifecycle.is_none());
    for issue in issues {
        let Place::Section(at) = issue.place else { continue };
        entries.push((IndexSection::Open(at), format!("- {}{}\n", clip(&issue.line, 180), crate::compact::instruction_marker(&issue.line))));
    }
    for (section, view) in views {
        for line in conflict_lines(view) {
            entries.push((IndexSection::Conflicts, line));
        }
        // Parts and what is in no section are reached through their
        // entity or the tools.
        let Place::Section(at) = *section else { continue };
        match &behaviours.sections()[at] {
            s if s.parts => {}
            s if s.always_on.is_some() => entries.push((IndexSection::Rules(at), index_line(view, meanings, rules))),
            _ if first_listed == Some(at) => entries.push((IndexSection::Listed(at), index_line(view, meanings, concepts))),
            _ => entries.push((IndexSection::Listed(at), index_line(view, meanings, assets))),
        }
    }
    entries.sort_by_key(|(section, _)| *section);

    let mut out = String::from(
        "# Team context (index)\n\nWhat the team's ontology holds and where to look, not every detail. Before relying on \
         an entity, read it with the ontology tools when you have them: `ontology_entity(<id>)` for its facts, caveats \
         and sources; `ontology_context(terms)` for several.\n",
    );
    if pending > 0 {
        out.push_str(&format!("\n{pending} proposal(s) await review; they are not facts.\n"));
    }
    let mut omitted = 0;
    let mut current = None;
    for (section, text) in &entries {
        let heading = if current != Some(*section) { format!("\n## {}\n\n", section.title(behaviours)) } else { String::new() };
        if out.len() + heading.len() + text.len() > max_chars {
            omitted += 1;
            continue;
        }
        out.push_str(&heading);
        out.push_str(text);
        current = Some(*section);
    }
    if omitted > 0 {
        out.push_str(&format!("\n_{omitted} more lines did not fit; use `ontology_search` to find the rest._\n"));
    }
    (out, omitted)
}

/// The index style: see the module documentation.
fn render_index(workspace: &Workspace, store: &dyn Store, options: &DigestOptions) -> Result<String> {
    let team = crate::compact::team_sources(workspace, store)?;
    let schema = workspace.schema(store)?;
    let now = workspace.now();
    let resolver = workspace.resolver(Some(now.clone()));
    let renderer = Renderer { team: &team, marks: &Marks::load(workspace) };
    let behaviours = Behaviours::load(workspace, store)?;

    let meanings = Meanings::load(workspace, store, &behaviours, &now)?;

    let scope = if options.fixed_issues { Scope::All } else { Scope::Current(now) };
    let issues = issues::known_issues(workspace, store, None, &scope)?;
    let issue_ids: BTreeSet<&str> = issues.iter().map(|i| i.id.as_str()).collect();
    let mut views = Vec::new();
    // Known issues in scope have their own index lines, but a question that
    // names one still gets it in full.
    let mut issue_views = Vec::new();
    for subject in store.subjects()? {
        let mut records = store.records_about(&subject)?;
        records.extend(proposals::pending_records(store, &subject)?);
        let view = crate::sharing::own_values(resolver.resolve_entity(&subject, &records, &schema));
        if issue_ids.contains(subject.as_str()) {
            issue_views.push(view);
        } else if let Some(section) = place_of(&behaviours, &view).filter(|_| renderer.worth_listing(&view)) {
            views.push((section, view));
        }
    }
    let pending = store.proposals(Some(ProposalStatus::Pending))?.len();

    // Every entity on a line matters more than long definitions: shorten the
    // definitions until everything fits, and only then leave lines out.
    let mut out = String::new();
    for widths in INDEX_WIDTHS {
        let omitted;
        (out, omitted) = index_text((&behaviours, &meanings), &issues, &views, pending, widths, options.max_chars);
        if omitted == 0 {
            break;
        }
    }

    if let Some(question) = &options.expand_for {
        let views: Vec<&EntityView> = issue_views.iter().chain(views.iter().map(|(_, v)| v)).collect();
        let question = question.to_lowercase();
        let named: Vec<&EntityView> = views.into_iter().filter(|v| names_of(v).iter().any(|n| names(&question, n))).collect();
        if !named.is_empty() {
            let mut details = String::from("\n## In full: what the question names\n\n");
            let mut left_out = 0;
            for view in named {
                let text = renderer.entity(view, &meanings);
                if details.len() + text.len() > EXPANSION_MAX_CHARS {
                    left_out += 1;
                    continue;
                }
                details.push_str(&text);
            }
            if left_out > 0 {
                details.push_str(&format!("\n_{left_out} more named entities did not fit; read them with `ontology_entity`._\n"));
            }
            out.push_str(&details);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_keeps_short_text_and_marks_a_cut() {
        assert_eq!(clip("one  two\nthree", 50), "one two three");
        assert_eq!(clip("abcdefghij", 5), "abcd…");
        assert_eq!(clip("ééééé", 3), "éé…", "cuts on characters, not bytes");
    }

    #[test]
    fn names_matches_whole_words_only() {
        assert!(names("why does fct_mrr drop?", "fct_mrr"));
        assert!(names("what is mrr?", "MRR"));
        assert!(names("how many customers?", "customer") && names("which addresses?", "address"));
        assert!(!names("customersupport", "customer"));
        assert!(!names("what is the mrr_legacy grain?", "mrr"), "part of a longer name");
        assert!(!names("summary", "mmary"));
        assert!(!names("a b", "a"), "names under three characters are ignored");
        assert_eq!(short_name("model.acme.fct_mrr"), "fct_mrr");
        assert_eq!(short_name("concept:mrr"), "mrr");
        assert_eq!(short_name("model.acme.orders#order_id"), "orders");
    }
}
