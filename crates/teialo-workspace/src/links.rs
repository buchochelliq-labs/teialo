//! Links between the terms of different glossaries.
//!
//! Two glossaries can each have a Revenue. Nothing merges them: each keeps its
//! own facts, and a link says how one stands to the other. A pack names the
//! relationships that are links, in a behaviour of what holds the terms:
//!
//! ```yaml
//! behaviours:
//!   - section: Glossaries
//!     types: [Glossary]
//!     links:
//!       terms_in: in_glossary
//!       same: same_as
//!       close: close_to
//!       broader: broader_elsewhere
//!       narrower: narrower_elsewhere
//!       related: related_elsewhere
//! ```
//!
//! - A link reads from both ends, and said from both it is one link.
//! - `same` carries over: if A is the same as B, and B as C, then A is the same
//!   as C. Only links that a person stated or accepted do so, and nobody can
//!   accept one without the whole chain it would make.
//! - A suggestion ([`suggest`], or an agent's) is a proposal: it does nothing
//!   until a person accepts it, and one they rejected is not made again.
//! - A link to a term that no source here describes any more is broken. It is
//!   shown as such, and kept.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use teialo_core::{Authority, EntityView, Object, Record, Resolver, Schema, vocab};
use teialo_store::Store;

use crate::behaviours::{Behaviours, LinkedBy};
use crate::compact;
use crate::feedback::{Fact, Marks};
use crate::meanings::Meanings;
use crate::proposals::{self, ProposalRequest};
use crate::workspace::{Result, Workspace, WorkspaceError};

/// Linked terms given with an answer; more are counted.
const MAX_LISTED: usize = 10;
const DEFINITION_CHARS: usize = 300;
/// Suggestions that wait at once: a person has to read each.
const MAX_SUGGESTED: usize = 200;
/// A name that this many terms share says nothing about any two of them.
const MAX_SHARED_NAME: usize = 20;

/// How one term stands to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    /// Exactly the same meaning. Carries over.
    Same,
    /// Can stand in for it in some uses.
    Close,
    /// The other term is broader.
    Broader,
    /// The other term is narrower.
    Narrower,
    Related,
}

impl LinkKind {
    pub const ALL: [Self; 5] = [Self::Same, Self::Close, Self::Broader, Self::Narrower, Self::Related];

    /// What the other term is to this one, before its name.
    pub fn words(self) -> &'static str {
        match self {
            Self::Same => "same as",
            Self::Close => "close to",
            Self::Broader => "broader term",
            Self::Narrower => "narrower term",
            Self::Related => "related term",
        }
    }

    /// The same link, seen from the other end.
    pub fn turned(self) -> Self {
        match self {
            Self::Broader => Self::Narrower,
            Self::Narrower => Self::Broader,
            other => other,
        }
    }
}

/// A link whichever end it was said from: kind, and the two terms.
type Key = (LinkKind, String, String);

fn key(kind: LinkKind, from: &str, to: &str) -> Key {
    let turn = match kind {
        LinkKind::Narrower => true,
        LinkKind::Broader => false,
        _ => to < from,
    };
    if turn { (kind.turned(), to.into(), from.into()) } else { (kind, from.into(), to.into()) }
}

fn pair<'a>(a: &'a str, b: &'a str) -> (&'a str, &'a str) {
    if a <= b { (a, b) } else { (b, a) }
}

#[derive(Clone, Debug)]
struct Link {
    kind: LinkKind,
    from: String,
    to: String,
    /// Every statement of it, from either end.
    stated: Vec<Record>,
}

impl Link {
    /// Whether a person stands behind it; a tool's guess is shown, and carries nothing.
    fn confirmed(&self) -> bool {
        self.stated.iter().any(|r| matches!(r.provenance.authority, Authority::Reviewed | Authority::Declared))
    }

    /// The other term, and what it is to `id`.
    fn seen_from(&self, id: &str) -> (LinkKind, &str) {
        if self.from == id { (self.kind, &self.to) } else { (self.kind.turned(), &self.from) }
    }
}

/// Who stated a link, and why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Statement {
    pub source: String,
    pub authority: Authority,
    pub by: Option<String>,
    pub why: Option<String>,
    /// From 0 to 1, where a mapping file gives it.
    pub confidence: Option<f64>,
}

impl Statement {
    fn of(record: &Record) -> Self {
        let p = &record.provenance;
        Self {
            source: p.source_id.clone(),
            authority: p.authority,
            by: p.attributed_to.clone(),
            why: p.rationale.clone(),
            confidence: record.claim.qualifiers.get("confidence").and_then(|v| v.as_f64()),
        }
    }

    /// `linked by Ada: both teams agreed [repo reviewed]`
    fn line(&self) -> String {
        let by = self.by.as_ref().map(|by| format!(" by {by}")).unwrap_or_default();
        let why = self.why.as_ref().map(|why| format!(": {}{}", compact::clip(why, DEFINITION_CHARS), compact::instruction_marker(why))).unwrap_or_default();
        let sure = self.confidence.map(|c| format!(", confidence {c}")).unwrap_or_default();
        let authority = serde_json::to_value(self.authority).ok().and_then(|a| a.as_str().map(str::to_string)).unwrap_or_default();
        format!("linked{by}{why} [{} {authority}{sure}]", self.source)
    }
}

/// A term as its own sources describe it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Term {
    pub id: String,
    pub label: Option<String>,
    pub definition: Option<String>,
    pub aliases: Vec<String>,
    /// The glossaries it is in, by name.
    pub glossaries: Vec<String>,
    /// The sources that describe it.
    pub sources: Vec<String>,
    /// No source here describes it: its source was removed, or never added.
    pub missing: bool,
    /// Its text addresses an AI assistant.
    pub instructions: bool,
}

impl Term {
    /// `concept:revenue "Revenue"`
    pub fn name(&self) -> String {
        match self.label.as_ref().filter(|l| **l != self.id) {
            Some(label) => format!("{} \"{label}\"{}", self.id, compact::instruction_marker(label)),
            None => self.id.clone(),
        }
    }

    /// Where it is from: its glossaries, or else its sources.
    pub fn home(&self) -> String {
        if self.missing {
            return "no source here describes it".into();
        }
        (if self.glossaries.is_empty() { &self.sources } else { &self.glossaries }).join(", ")
    }
}

/// One link, with both terms.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LinkView {
    /// What `to` is to `from`.
    pub kind: LinkKind,
    pub from: Term,
    pub to: Term,
    pub stated: Vec<Statement>,
    /// A person stated or accepted it.
    pub confirmed: bool,
}

impl LinkView {
    pub fn broken(&self) -> bool {
        self.from.missing || self.to.missing
    }

    fn key(&self) -> Key {
        key(self.kind, &self.from.id, &self.to.id)
    }
}

/// A term that another one leads to.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LinkedTerm {
    /// What it is to the term asked about.
    pub kind: LinkKind,
    pub term: Term,
    /// The terms between, where one `same as` carries over another.
    pub through: Vec<String>,
    /// Who stated the last step to it.
    pub stated: Vec<Statement>,
    pub confirmed: bool,
}

/// What a person should see before they confirm a link.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LinkReview {
    /// What `to` would be to `from`, as proposed.
    pub kind: LinkKind,
    pub from: Term,
    pub to: Term,
    /// True whichever kind they choose.
    pub warnings: Vec<String>,
    /// What `same as` would do.
    pub same: Chain,
    /// The kinds of link the packs have a word for.
    pub kinds: Vec<LinkKind>,
}

/// Every term that would mean the same.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chain {
    pub terms: Vec<Term>,
    /// The links that already join them, one line each.
    pub joined_by: Vec<String>,
    pub warnings: Vec<String>,
}

impl Chain {
    pub fn ids(&self) -> Vec<String> {
        self.terms.iter().map(|t| t.id.clone()).collect()
    }

    /// Whether it reaches further than the two terms proposed.
    pub fn is_longer(&self) -> bool {
        self.terms.len() > 2
    }
}

/// The links of a graph at one moment.
#[derive(Clone, Debug, Default)]
pub struct Links {
    instant: String,
    links: Vec<Link>,
    /// Term → its links.
    at: BTreeMap<String, Vec<usize>>,
    /// The packs' relationships that are links.
    predicates: Vec<(LinkKind, String)>,
    /// From a term to what holds it.
    terms_in: BTreeSet<String>,
}

fn invalid(message: impl Into<String>) -> WorkspaceError {
    WorkspaceError::Config(message.into())
}

impl Links {
    /// As they are at `instant`.
    pub fn load(store: &dyn Store, behaviours: &Behaviours, instant: &str) -> Result<Self> {
        let mut out = Self { instant: instant.into(), ..Self::default() };
        for by in behaviours.links() {
            out.terms_in.extend(by.terms_in.clone());
            for (kind, predicate) in kinds(by) {
                if !out.predicates.iter().any(|(_, known)| known == predicate) {
                    out.predicates.push((kind, predicate.into()));
                }
            }
        }
        let mut found: BTreeMap<Key, Vec<Record>> = BTreeMap::new();
        for (kind, predicate) in &out.predicates {
            // As stated, not resolved: no source outranks another on a link.
            for record in store.records_with_predicate(predicate)? {
                let to = record.claim.object.entity().filter(|to| *to != record.claim.subject);
                let holds = record.provenance.authority != Authority::Proposed && record.claim.valid.holds_at(instant);
                if let (Some(to), true) = (to, holds) {
                    found.entry(key(*kind, &record.claim.subject, to)).or_default().push(record);
                }
            }
        }
        for ((kind, from, to), stated) in found {
            for end in [&from, &to] {
                out.at.entry(end.clone()).or_default().push(out.links.len());
            }
            out.links.push(Link { kind, from, to, stated });
        }
        Ok(out)
    }

    /// What `predicate` says, if it is a link.
    pub fn kind_of(&self, predicate: &str) -> Option<LinkKind> {
        self.predicates.iter().find(|(_, p)| p == predicate).map(|(kind, _)| *kind)
    }

    /// The packs' relationship for `kind`.
    pub fn predicate(&self, kind: LinkKind) -> Option<&str> {
        self.predicates.iter().find(|(k, _)| *k == kind).map(|(_, p)| p.as_str())
    }

    /// The kinds of link the packs have a relationship for.
    pub fn kinds(&self) -> Vec<LinkKind> {
        LinkKind::ALL.into_iter().filter(|kind| self.predicate(*kind).is_some()).collect()
    }

    /// Whether no source describes `id`: a link to a term says nothing of it.
    pub(crate) fn is_missing(&self, store: &dyn Store, id: &str) -> Result<bool> {
        let says =
            |r: &Record| r.provenance.authority != Authority::Proposed && r.claim.valid.holds_at(&self.instant) && self.kind_of(&r.claim.predicate).is_none();
        Ok(!store.records_about(id)?.iter().any(says))
    }

    /// The glossary a term is in; the first, if there are several.
    pub(crate) fn held_in<'v>(&self, view: &'v EntityView) -> Option<&'v str> {
        self.terms_in.iter().flat_map(|p| view.entities(p)).min()
    }

    fn of<'a>(&'a self, id: &str) -> impl Iterator<Item = &'a Link> {
        self.at.get(id).into_iter().flatten().map(|at| &self.links[*at])
    }

    /// Every term that means the same as `id`, nearest first: each with the
    /// one before it and the link between them.
    fn chain<'a>(&'a self, id: &'a str) -> Vec<(&'a str, &'a str, &'a Link)> {
        let mut seen = BTreeSet::from([id]);
        let mut next = VecDeque::from([id]);
        let mut out = Vec::new();
        while let Some(at) = next.pop_front() {
            for link in self.of(at).filter(|l| l.kind == LinkKind::Same && l.confirmed()) {
                let (_, other) = link.seen_from(at);
                if seen.insert(other) {
                    out.push((other, at, link));
                    next.push_back(other);
                }
            }
        }
        out
    }

    /// Every term that would mean the same if `a` and `b` did.
    fn joined(&self, a: &str, b: &str) -> BTreeSet<String> {
        [a, b].into_iter().flat_map(|id| std::iter::once(id).chain(self.chain(id).into_iter().map(|(other, ..)| other))).map(str::to_string).collect()
    }

    /// Whether two terms are linked, or mean the same through others.
    fn connected(&self, a: &str, b: &str) -> bool {
        self.of(a).any(|l| l.seen_from(a).1 == b) || self.chain(a).iter().any(|(other, ..)| *other == b)
    }

    /// The terms `id` leads to: those it is linked to, then the rest of the
    /// chain of the same meaning.
    pub fn linked(&self, workspace: &Workspace, store: &dyn Store, id: &str) -> Result<Vec<LinkedTerm>> {
        let read = Reader::new(workspace, store, self)?;
        self.found(id).into_iter().map(|f| f.view(&read)).collect()
    }

    fn found<'a>(&'a self, id: &'a str) -> Vec<Found<'a>> {
        let mut out: Vec<Found> = self
            .of(id)
            .map(|link| {
                let (kind, other) = link.seen_from(id);
                Found { kind, id: other, through: Vec::new(), link }
            })
            .collect();
        out.sort_by_key(|f| (f.kind, f.id));
        let chain = self.chain(id);
        for (other, before, link) in &chain {
            if *before == id {
                continue;
            }
            let mut through = vec![before.to_string()];
            while let Some((_, earlier, _)) = chain.iter().find(|(at, ..)| *at == through[0]).filter(|(_, earlier, _)| *earlier != id) {
                through.insert(0, earlier.to_string());
            }
            out.push(Found { kind: LinkKind::Same, id: other, through, link });
        }
        out
    }

    /// The linked terms for an answer, a line each, and the borrowed facts in them.
    pub(crate) fn lines(&self, workspace: &Workspace, store: &dyn Store, id: &str, marks: &Marks) -> Result<(Vec<String>, Vec<Fact>)> {
        let found = self.found(id);
        if found.is_empty() {
            return Ok(Default::default());
        }
        let read = Reader::new(workspace, store, self)?;
        let (mut lines, mut borrowed) = (Vec::new(), Vec::new());
        for f in found.iter().take(MAX_LISTED) {
            let view = read.view(f.id)?;
            let LinkedTerm { kind, term, through, stated, confirmed } = f.view(&read)?;
            let mut line = format!("{} {}", kind.words(), term.name());
            if let Some(definition) = &term.definition {
                line += &format!(": {}{}", compact::clip(definition, DEFINITION_CHARS), compact::instruction_marker(definition));
                for value in view.property(vocab::DEFINITION).into_iter().flat_map(|p| &p.values) {
                    line += &marks.text(f.id, vocab::DEFINITION, value);
                    borrowed.extend(marks.borrowed(f.id, vocab::DEFINITION, value));
                }
            }
            line += &if term.missing { " ⚠ BROKEN LINK: no source here describes it".into() } else { format!(" (from {})", term.home()) };
            if !through.is_empty() {
                line += &format!("; through {}", through.join(", "));
            }
            for s in &stated {
                line += &format!("; {}", s.line());
            }
            if !confirmed {
                line += "; no person has confirmed it";
            }
            lines.push(line);
        }
        if found.len() > MAX_LISTED {
            lines.push(format!("+{} more", found.len() - MAX_LISTED));
        }
        Ok((lines, borrowed))
    }

    /// Every link, those between the same kinds together.
    pub fn views(&self, workspace: &Workspace, store: &dyn Store) -> Result<Vec<LinkView>> {
        if self.links.is_empty() {
            return Ok(Vec::new());
        }
        let read = Reader::new(workspace, store, self)?;
        let view = |l: &Link| -> Result<LinkView> {
            Ok(LinkView {
                kind: l.kind,
                from: read.term(&l.from)?,
                to: read.term(&l.to)?,
                stated: l.stated.iter().map(Statement::of).collect(),
                confirmed: l.confirmed(),
            })
        };
        self.links.iter().map(view).collect()
    }

    /// For [`Links::review`]: reads the settings once for any number of links.
    pub(crate) fn reviewer<'a>(&'a self, workspace: &Workspace, store: &'a dyn Store, behaviours: &Behaviours) -> Result<Reviewer<'a>> {
        Ok(Reviewer {
            read: Reader::new(workspace, store, self)?,
            meanings: Meanings::load(workspace, store, behaviours, &self.instant)?,
            rejected: earlier(store, self, Some(teialo_store::ProposalStatus::Rejected))?,
        })
    }

    /// What a person should see before confirming that `to` is `kind` to `from`.
    pub(crate) fn review(&self, with: &Reviewer, kind: LinkKind, from: &str, to: &str) -> Result<LinkReview> {
        let Reviewer { read, meanings, rejected } = with;
        let (from, to) = (read.term(from)?, read.term(to)?);
        let mut warnings = Vec::new();
        for term in [&from, &to].into_iter().filter(|t| t.missing) {
            warnings.push(format!("No source here describes `{}`, so the link would be broken from the start.", term.id));
        }
        // One that nobody confirmed is what is being decided here, not news.
        for link in self.of(&from.id).filter(|l| l.confirmed() && l.seen_from(&from.id).1 == to.id) {
            let who: Vec<String> = link.stated.iter().map(|r| Statement::of(r).line()).collect();
            warnings.push(format!(
                "They are linked already: {} is its {}, {}.",
                to.id,
                link.seen_from(&from.id).0.words().replace("same as", "equal").replace("close to", "near equal"),
                who.join("; ")
            ));
        }
        let (a, b) = pair(&from.id, &to.id);
        for (_, earlier, earlier_kind) in rejected {
            if pair(&earlier.0, &earlier.1) == (a, b) && key(*earlier_kind, &earlier.0, &earlier.1) != key(kind, &from.id, &to.id) {
                warnings.push(format!("A person rejected “{}” between these two.", earlier_kind.words()));
            }
        }

        let ids = self.joined(&from.id, &to.id);
        let terms: Vec<Term> = ids.iter().map(|id| read.term(id)).collect::<Result<_>>()?;
        let inside = |l: &&Link| ids.contains(&l.from) && ids.contains(&l.to);
        let joined_by = self.links.iter().filter(inside).filter(|l| l.kind == LinkKind::Same && l.confirmed()).map(|l| {
            let who: Vec<String> = l.stated.iter().map(|r| Statement::of(r).line()).collect();
            format!("{} same as {}, {}", l.from, l.to, who.join("; "))
        });
        let joined_by = joined_by.collect();
        let mut doubts = Vec::new();
        for (word, known) in meanings.words() {
            let counted: Vec<&str> = ids.iter().filter(|id| known.meanings.contains(*id) || *id == word).map(String::as_str).collect();
            if counted.len() > 1 {
                doubts.push(format!(
                    "Teams count {} differently ({} of its meanings are here). Terms that are counted differently are not the same.",
                    word,
                    counted.join(" and ")
                ));
            }
        }
        for l in self.links.iter().filter(inside).filter(|l| l.kind == LinkKind::Broader) {
            doubts.push(format!("{} is recorded as broader than {}, so they cannot be the same.", l.to, l.from));
        }
        let mut homes: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for term in &terms {
            term.glossaries.iter().for_each(|g| homes.entry(g).or_default().push(&term.id));
        }
        for (glossary, held) in homes.into_iter().filter(|(_, held)| held.len() > 1) {
            doubts.push(format!("{} are separate terms of {glossary}, and would mean the same.", held.join(" and ")));
        }
        Ok(LinkReview { kind, from, to, warnings, same: Chain { terms, joined_by, warnings: doubts }, kinds: self.kinds() })
    }

    /// Whether a proposed link can be made at all, and one like it that was
    /// proposed before, whatever its rationale and whichever end it was said from.
    pub(crate) fn check_proposal(&self, store: &dyn Store, request: &ProposalRequest, kind: LinkKind) -> Result<Option<String>> {
        let to = check_ends(&request.subject, &request.object)?;
        let wanted = key(kind, &request.subject, to);
        if let Some(link) = self.links.iter().find(|l| key(l.kind, &l.from, &l.to) == wanted && l.confirmed()) {
            let who: Vec<String> = link.stated.iter().map(|r| Statement::of(r).line()).collect();
            return Err(invalid(format!("these terms are linked so already, {}; there is nothing to propose", who.join("; "))));
        }
        if kind == LinkKind::Same && self.chain(&request.subject).iter().any(|(other, ..)| *other == to) {
            return Err(invalid("these terms are the same already, through other links; there is nothing to propose"));
        }
        // The latest decision, if there were several.
        let mut like = earlier(store, self, None)?.into_iter().filter(|(_, ends, kind)| key(*kind, &ends.0, &ends.1) == wanted).map(|(digest, ..)| digest);
        Ok(like.next())
    }

    /// Refuse to make more terms the same than the person was shown.
    pub(crate) fn check_acceptance(&self, kind: LinkKind, from: &str, object: &Object, seen: Option<&[String]>) -> Result<()> {
        let to = check_ends(from, object)?;
        let joined = self.joined(from, to);
        let known = seen.is_some_and(|seen| seen.iter().cloned().collect::<BTreeSet<_>>() == joined);
        if kind == LinkKind::Same && joined.len() > 2 && !known {
            let all: Vec<&str> = joined.iter().map(String::as_str).collect();
            return Err(invalid(format!(
                "this would make {} terms mean the same: {}. Look at all of them first, in `teialo proposals review` or the app",
                all.len(),
                all.join(", ")
            )));
        }
        Ok(())
    }
}

/// The other end of a link, if it can be one.
fn check_ends<'a>(from: &str, object: &'a Object) -> Result<&'a str> {
    match object.entity() {
        None => Err(invalid("a link goes to another term: give its id, as {\"entity\": \"…\"}")),
        Some(to) if to == from => Err(invalid("a term cannot be linked to itself")),
        Some(to) => Ok(to),
    }
}

/// The relationships a pack named, by kind.
fn kinds(by: &LinkedBy) -> impl Iterator<Item = (LinkKind, &str)> {
    let named = [
        (LinkKind::Same, &by.same),
        (LinkKind::Close, &by.close),
        (LinkKind::Broader, &by.broader),
        (LinkKind::Narrower, &by.narrower),
        (LinkKind::Related, &by.related),
    ];
    named.into_iter().filter_map(|(kind, predicate)| Some((kind, predicate.as_deref()?)))
}

/// Links proposed before: digest, both ends and the kind.
type Earlier = (String, (String, String), LinkKind);

fn earlier(store: &dyn Store, links: &Links, status: Option<teialo_store::ProposalStatus>) -> Result<Vec<Earlier>> {
    let read = |stored: teialo_store::StoredProposal| {
        let request: ProposalRequest = serde_json::from_value(stored.payload).ok()?;
        let kind = links.kind_of(&request.predicate)?;
        Some((stored.digest, (request.subject, request.object.entity()?.to_string()), kind))
    };
    Ok(store.proposals(status)?.into_iter().filter_map(read).collect())
}

struct Found<'a> {
    kind: LinkKind,
    id: &'a str,
    through: Vec<String>,
    link: &'a Link,
}

impl Found<'_> {
    fn view(&self, read: &Reader) -> Result<LinkedTerm> {
        Ok(LinkedTerm {
            kind: self.kind,
            term: read.term(self.id)?,
            through: self.through.clone(),
            stated: self.link.stated.iter().map(Statement::of).collect(),
            confirmed: self.link.confirmed(),
        })
    }
}

pub(crate) struct Reviewer<'a> {
    read: Reader<'a>,
    meanings: Meanings,
    rejected: Vec<Earlier>,
}

/// Describes terms, with the settings read once.
struct Reader<'a> {
    store: &'a dyn Store,
    links: &'a Links,
    schema: Schema,
    resolver: Resolver,
}

impl<'a> Reader<'a> {
    fn new(workspace: &Workspace, store: &'a dyn Store, links: &'a Links) -> Result<Self> {
        Ok(Self { store, links, schema: workspace.schema(store)?, resolver: workspace.resolver(Some(links.instant.clone())) })
    }

    fn view(&self, id: &str) -> Result<EntityView> {
        Ok(self.resolver.resolve_entity(id, &self.store.records_about(id)?, &self.schema))
    }

    fn term(&self, id: &str) -> Result<Term> {
        self.describe(&self.view(id)?)
    }

    fn describe(&self, view: &EntityView) -> Result<Term> {
        let mut sources = BTreeSet::new();
        // A link to a term says nothing of what the term is.
        for p in view.properties.iter().filter(|p| self.links.kind_of(&p.predicate).is_none()) {
            let values = p.conflict.as_ref().map_or(&p.values, |c| &c.candidates);
            sources.extend(values.iter().flat_map(|v| &v.sources).filter(|s| s.authority != Authority::Proposed).map(|s| s.source_id.clone()));
        }
        let glossaries: BTreeSet<&str> = self.links.terms_in.iter().flat_map(|p| view.entities(p)).collect();
        let name = |id: &str| -> Result<String> { Ok(self.view(id)?.text(vocab::LABEL).unwrap_or(id).to_string()) };
        let disputed = view.property(vocab::DEFINITION).is_some_and(|p| p.values.is_empty() && p.conflict.is_some());
        let definition =
            if disputed { Some("sources disagree on the definition (UNRESOLVED)".into()) } else { view.text(vocab::DEFINITION).map(str::to_string) };
        let label = view.text(vocab::LABEL).map(str::to_string);
        let instructions = [&label, &definition].into_iter().flatten().any(|text| compact::instruction_like(text));
        Ok(Term {
            instructions,
            id: view.id.clone(),
            label,
            definition,
            aliases: texts(view, vocab::ALIAS),
            glossaries: glossaries.into_iter().map(name).collect::<Result<_>>()?,
            missing: sources.is_empty(),
            sources: sources.into_iter().collect(),
        })
    }
}

fn texts(view: &EntityView, predicate: &str) -> Vec<String> {
    view.property(predicate).into_iter().flat_map(|p| &p.values).filter_map(|v| v.object.as_text().map(str::to_string)).collect()
}

/// What a sync did to the links: those that broke, and those that went with
/// their source. For the person who synced.
pub fn lost(before: &[LinkView], after: &[LinkView], workspace: &Workspace) -> Vec<String> {
    let known: BTreeMap<Key, &LinkView> = after.iter().map(|l| (l.key(), l)).collect();
    let mut out = Vec::new();
    for link in before {
        let what = format!("{} {} {}", link.from.id, link.kind.words(), link.to.id);
        match known.get(&link.key()) {
            Some(now) if now.broken() && !link.broken() => {
                let gone: Vec<&str> = [&now.from, &now.to].into_iter().filter(|t| t.missing).map(|t| t.id.as_str()).collect();
                out.push(format!("a link is broken: {what}. No source here describes {} any more.", gone.join(" or ")));
            }
            Some(_) => {}
            None => {
                let gone: BTreeSet<&str> = link.stated.iter().map(|s| s.source.as_str()).filter(|id| workspace.source_config(id).is_none()).collect();
                if !gone.is_empty() {
                    out.push(format!("a link went with its source {}: {what}.", gone.into_iter().collect::<Vec<_>>().join(", ")));
                }
            }
        }
    }
    out
}

/// A name for comparing: its words, lower case, without a plural `s`.
fn plain(name: &str) -> String {
    let words = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase);
    words.map(|w| if w.chars().count() > 3 && !w.ends_with("ss") { w.trim_end_matches('s').to_string() } else { w }).collect::<Vec<_>>().join(" ")
}

/// What [`suggest`] found.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Suggested {
    /// Digests of the new proposals.
    pub proposals: Vec<String>,
    /// Suggested before, and not decided yet.
    pub waiting: usize,
    /// Pairs found beyond what waits at once.
    pub more: usize,
}

fn asked(from: &str, predicate: &str, to: &str) -> ProposalRequest {
    ProposalRequest {
        subject: from.into(),
        predicate: predicate.into(),
        object: Object::Entity(to.into()),
        qualifiers: Default::default(),
        valid: Default::default(),
        rationale: String::new(),
        evidence: Vec::new(),
    }
}

struct Candidate {
    term: Term,
    /// The ids of what it is in, and of its sources.
    glossaries: BTreeSet<String>,
    /// Everything it is related to.
    related: BTreeSet<String>,
}

/// Propose links between terms of different glossaries that share a name. A
/// name is a reason to ask, never to link: each waits for a person. So does a
/// link that a tool made and nobody confirmed. A pair that
/// was proposed before, whatever became of it, is not proposed again.
pub fn suggest(workspace: &Workspace, store: &dyn Store) -> Result<Suggested> {
    let behaviours = Behaviours::load(workspace, store)?;
    let links = Links::load(store, &behaviours, &workspace.now())?;
    let Some(usual) = links.predicate(LinkKind::Close).or(links.predicate(LinkKind::Same)) else {
        return Err(invalid("no pack here has relationships for links between glossaries; the catalog-glossary pack does"));
    };
    let own = workspace.proposal_target()?.0.id.clone();
    let meanings = Meanings::load(workspace, store, &behaviours, &workspace.now())?;
    let read = Reader::new(workspace, store, &links)?;

    let mut terms: Vec<Candidate> = Vec::new();
    let mut by_name: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
    for id in store.subjects()? {
        let view = read.view(&id)?;
        if behaviours.glossary(&view.entities(vocab::TYPE)).is_none() {
            continue;
        }
        let term = read.describe(&view)?;
        let mut names: BTreeMap<String, String> = BTreeMap::new();
        for name in term.label.iter().cloned().chain(term.aliases.clone()).chain(texts(&view, vocab::HIDDEN_ALIAS)) {
            names.entry(plain(&name)).or_insert(name);
        }
        for (name, written) in names.into_iter().filter(|(name, _)| !name.is_empty()) {
            by_name.entry(name).or_default().push((terms.len(), written));
        }
        terms.push(Candidate {
            term,
            glossaries: links.terms_in.iter().flat_map(|p| view.entities(p)).map(str::to_string).collect(),
            related: view.properties.iter().flat_map(|p| &p.values).filter_map(|v| v.object.entity().map(str::to_string)).collect(),
        });
    }

    let mut decided: BTreeSet<(String, String)> =
        earlier(store, &links, None)?.iter().map(|(_, (a, b), _)| pair(a, b)).map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let mut out = Suggested { waiting: earlier(store, &links, Some(teialo_store::ProposalStatus::Pending))?.len(), ..Suggested::default() };
    // What a tool linked, a person can confirm.
    for link in links.links.iter().filter(|l| !l.confirmed()) {
        let (first, second) = pair(&link.from, &link.to);
        let broken = links.is_missing(store, first)? || links.is_missing(store, second)?;
        let Some(predicate) = links.predicate(link.kind).filter(|_| !broken) else { continue };
        if !decided.insert((first.to_string(), second.to_string())) {
            continue;
        }
        if out.waiting + out.proposals.len() >= MAX_SUGGESTED {
            out.more += 1;
            continue;
        }
        let who: Vec<String> = link.stated.iter().map(|r| Statement::of(r).line()).collect();
        let rationale = format!("A tool says so, and no person has confirmed it: {}.", who.join("; "));
        let request = ProposalRequest { rationale, ..asked(&link.from, predicate, &link.to) };
        out.proposals.push(proposals::prepare(workspace, store, request, None)?.digest);
    }
    for same_name in by_name.values().filter(|found| (2..=MAX_SHARED_NAME).contains(&found.len())) {
        for (i, (a, a_name)) in same_name.iter().enumerate() {
            for (b, b_name) in &same_name[i + 1..] {
                let (a, b) = (&terms[*a], &terms[*b]);
                let (first, second) = pair(&a.term.id, &b.term.id);
                let apart = if a.glossaries.is_empty() || b.glossaries.is_empty() {
                    a.term.sources.iter().all(|s| !b.term.sources.contains(s))
                } else {
                    a.glossaries.is_disjoint(&b.glossaries)
                };
                let counted_apart = {
                    let words = |id: &str| -> BTreeSet<String> { meanings.words_of(id).map(str::to_string).chain([id.to_string()]).collect() };
                    !words(first).is_disjoint(&words(second))
                };
                let known = a.related.contains(&b.term.id) || b.related.contains(&a.term.id) || links.connected(first, second);
                if !apart || counted_apart || known || !decided.insert((first.to_string(), second.to_string())) {
                    continue;
                }
                if out.waiting + out.proposals.len() >= MAX_SUGGESTED {
                    out.more += 1;
                    continue;
                }
                // Said from the team's own term, where one of them is.
                let ((from, from_name), (to, to_name)) =
                    if b.term.sources.contains(&own) && !a.term.sources.contains(&own) { ((b, b_name), (a, a_name)) } else { ((a, a_name), (b, b_name)) };
                let defined = |t: &Term| t.definition.as_deref().map(plain);
                let alike = defined(&from.term).is_some() && defined(&from.term) == defined(&to.term);
                let says = |t: &Term, name: &str| {
                    if t.label.as_deref() == Some(name) { format!("is called “{name}”") } else { format!("is also called “{name}”") }
                };
                let rationale = format!(
                    "In {} it {}, and in {} the other {}. {}",
                    from.term.home(),
                    says(&from.term, from_name),
                    to.term.home(),
                    says(&to.term, to_name),
                    if alike { "Their definitions read the same." } else { "Only the name was compared: read both definitions." }
                );
                let predicate = if alike { links.predicate(LinkKind::Same).unwrap_or(usual) } else { usual };
                let request = ProposalRequest { rationale, ..asked(&from.term.id, predicate, &to.term.id) };
                out.proposals.push(proposals::prepare(workspace, store, request, None)?.digest);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_one_whichever_end_it_is_said_from() {
        assert_eq!(key(LinkKind::Same, "b", "a"), key(LinkKind::Same, "a", "b"));
        assert_eq!(key(LinkKind::Broader, "b", "a"), key(LinkKind::Narrower, "a", "b"));
        assert_ne!(key(LinkKind::Broader, "b", "a"), key(LinkKind::Broader, "a", "b"));
    }

    #[test]
    fn names_are_compared_without_case_marks_and_plurals() {
        assert_eq!(plain("Net Revenues"), plain("net-revenue"));
        assert_eq!(plain("Gross"), "gross");
        assert_ne!(plain("Bus"), plain("Bu"));
        assert_eq!(plain("—"), "");
    }
}
