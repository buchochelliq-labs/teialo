//! Build a graph in a few lines, for a test: in memory, with no files, and
//! with a fixed clock, so what it answers is the same on every run.
//!
//! ```
//! use teialo_testkit::{Authority, Layer, graph};
//!
//! let cases = graph()
//!     // What the firm agreed, which wins where sources disagree: it comes first.
//!     .source("firm", Layer::Repository, Authority::Reviewed)
//!     .is_a("matter:acme-v-globex", "Matter")
//!     .fact("matter:acme-v-globex", "status", "stayed")
//!     // What the court's list says.
//!     .source("court-list", Layer::Central, Authority::Declared)
//!     .fact("matter:acme-v-globex", "status", "listed")
//!     .build();
//!
//! assert_eq!(cases.value("matter:acme-v-globex", "status"), Some("stayed".into()));
//! ```

use std::collections::BTreeMap;
use std::ops::Deref;

use teialo_core::{Authority, Claim, Layer, Object, Page, Provenance, Record, Source, SourceError, SourceInfo, vocab};
use teialo_workspace::digest::DigestOptions;
use teialo_workspace::graph::{ContextRequest, EntityRequest, Graph, GraphError, OverviewRequest, SearchRequest};
use teialo_workspace::pack::PackText;

/// The time a fixture's graph takes as now, unless [`GraphFixtureBuilder::now`]
/// sets another.
pub const NOW: &str = "2025-01-01T00:00:00Z";

/// The source of facts stated before any [`GraphFixtureBuilder::source`].
pub const TEAM: &str = "team";

/// Start a graph: see [`GraphFixtureBuilder`].
pub fn graph() -> GraphFixtureBuilder {
    GraphFixtureBuilder { sources: Vec::new(), current: None, priority: None, now: NOW.into() }
}

enum Stated {
    Facts { id: String, layer: Layer, authority: Authority, claims: Vec<Claim> },
    Source(Box<dyn Source>),
}

/// Facts and packs for a [`GraphFixture`], in the order they are stated.
///
/// A fact belongs to the source named last by [`source`](Self::source); with
/// none, to `team`, a reviewed source of the repository layer. Where sources
/// disagree, the one stated first wins, unless [`priority`](Self::priority)
/// says otherwise.
pub struct GraphFixtureBuilder {
    sources: Vec<Stated>,
    /// Where the facts that follow go: the source named last.
    current: Option<usize>,
    priority: Option<Vec<String>>,
    now: String,
}

impl GraphFixtureBuilder {
    /// The source of the facts that follow. Naming a source again goes on
    /// with it: it keeps its place, layer and authority.
    pub fn source(mut self, id: &str, layer: Layer, authority: Authority) -> Self {
        let stated = self.sources.iter().position(|s| matches!(s, Stated::Facts { id: stated, .. } if stated == id));
        self.current = Some(stated.unwrap_or_else(|| {
            self.sources.push(Stated::Facts { id: id.into(), layer, authority, claims: Vec::new() });
            self.sources.len() - 1
        }));
        self
    }

    /// A claim as it is: for one with a qualifier or a time it holds for.
    pub fn claim(mut self, claim: Claim) -> Self {
        if self.current.is_none() {
            self = self.source(TEAM, Layer::Repository, Authority::Reviewed);
        }
        if let Some(Stated::Facts { claims, .. }) = self.current.and_then(|at| self.sources.get_mut(at)) {
            claims.push(claim);
        }
        self
    }

    /// `subject` has `value` for `predicate`: text, a number, true or false.
    pub fn fact(self, subject: &str, predicate: &str, value: impl Into<serde_json::Value>) -> Self {
        self.claim(Claim::literal(subject, predicate, value))
    }

    /// `subject` is related to the entity `target` by `predicate`.
    pub fn link(self, subject: &str, predicate: &str, target: &str) -> Self {
        self.claim(Claim::relation(subject, predicate, target))
    }

    /// `id` is of the type `type_id`.
    pub fn is_a(self, id: &str, type_id: &str) -> Self {
        self.link(id, vocab::TYPE, type_id)
    }

    /// The name people use for `id`.
    pub fn label(self, id: &str, label: &str) -> Self {
        self.fact(id, vocab::LABEL, label)
    }

    /// What `id` means, in a sentence.
    pub fn definition(self, id: &str, definition: &str) -> Self {
        self.fact(id, vocab::DEFINITION, definition)
    }

    /// A pack's YAML, as a source called `id`: its types, predicates and
    /// behaviours, and any entities it states. For a pack kept in your crate,
    /// `include_str!` it.
    pub fn pack(self, id: &str, layer: Layer, yaml: &str) -> Self {
        self.with(PackText::new(id, layer).file(format!("{id}.yaml"), yaml))
    }

    /// Any other source, such as your own [`Source`].
    pub fn with(mut self, source: impl Source + 'static) -> Self {
        self.sources.push(Stated::Source(Box::new(source)));
        self
    }

    /// Source ids, the one that wins a disagreement first. By default, the
    /// order the sources were stated in.
    pub fn priority<I: Into<String>>(mut self, ids: impl IntoIterator<Item = I>) -> Self {
        self.priority = Some(ids.into_iter().map(Into::into).collect());
        self
    }

    /// The time the graph takes as now (RFC 3339), for facts that hold for a
    /// time. By default [`NOW`].
    pub fn now(mut self, time: &str) -> Self {
        self.now = time.into();
        self
    }

    /// The graph, synced. Panics, with the reason, if a source cannot be read.
    #[track_caller]
    pub fn build(self) -> GraphFixture {
        self.try_build().unwrap_or_else(|e| panic!("the fixture's graph could not be built: {e}"))
    }

    /// [`build`](Self::build), for a test of what is refused.
    pub fn try_build(self) -> Result<GraphFixture, GraphError> {
        let mut builder = Graph::builder().at(self.now.clone());
        let mut order = Vec::new();
        for stated in self.sources {
            let source: Box<dyn Source> = match stated {
                Stated::Facts { id, layer, authority, claims } => Box::new(Facts::new(&id, layer, authority, claims, &self.now)),
                Stated::Source(source) => source,
            };
            let id = source.info().id;
            if !order.contains(&id) {
                order.push(id);
            }
            builder = builder.source(Shared(source));
        }
        let graph = builder.priority(self.priority.unwrap_or(order)).build()?;
        for report in graph.sync(&Default::default())? {
            if let teialo_workspace::SyncOutcome::Failed { error, .. } = report.outcome {
                return Err(GraphError::Config(format!("source `{}`: {error}", report.source_id)));
            }
        }
        Ok(GraphFixture { graph })
    }
}

/// Facts stated in a test, read at the fixture's time.
struct Facts {
    info: SourceInfo,
    records: Vec<Record>,
}

impl Facts {
    fn new(id: &str, layer: Layer, authority: Authority, claims: Vec<Claim>, now: &str) -> Self {
        let records = claims
            .into_iter()
            .map(|claim| {
                let mut provenance = Provenance::new(id, layer, authority);
                provenance.retrieved_at = Some(now.to_string());
                Record { claim, provenance }
            })
            .collect();
        Self { info: SourceInfo { id: id.into(), kind: "test".into(), layer }, records }
    }
}

impl Source for Facts {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    fn fetch(&self, _cursor: Option<&str>) -> Result<Page, SourceError> {
        let version = format!("sha256:{}", teialo_core::digest::canonical_digest(&self.records));
        Ok(Page { records: self.records.clone(), next_cursor: None, version: Some(version) })
    }
}

struct Shared(Box<dyn Source>);

impl Source for Shared {
    fn info(&self) -> SourceInfo {
        self.0.info()
    }

    fn fetch(&self, cursor: Option<&str>) -> Result<Page, SourceError> {
        self.0.fetch(cursor)
    }
}

/// A graph for a test. It is a [`Graph`]: everything a host can ask, a test
/// can. The `show_` methods give an answer as text, for a snapshot or for
/// `contains`.
pub struct GraphFixture {
    graph: Graph,
}

impl Deref for GraphFixture {
    type Target = Graph;

    fn deref(&self) -> &Graph {
        &self.graph
    }
}

fn json<T: serde::Serialize>(answer: T) -> String {
    serde_json::to_string_pretty(&answer).expect("an answer is JSON")
}

impl GraphFixture {
    /// The graph itself, for code under test that keeps one. Code that
    /// borrows a `&Graph` can be given the fixture as it is.
    pub fn into_graph(self) -> Graph {
        self.graph
    }

    /// The value that holds for `predicate` of `id`, after the sources'
    /// priority: a literal as it is, a relation as the entity's id. `None` if
    /// there is none, or the sources' disagreement is not settled.
    #[track_caller]
    pub fn value(&self, id: &str, predicate: &str) -> Option<serde_json::Value> {
        self.values(id, predicate).into_iter().next()
    }

    /// Every value that holds for `predicate` of `id`.
    #[track_caller]
    pub fn values(&self, id: &str, predicate: &str) -> Vec<serde_json::Value> {
        let view = self.graph.view(id, None).unwrap_or_else(|e| panic!("{id}: {e}"));
        let Some(property) = view.as_ref().and_then(|v| v.property(predicate)) else { return Vec::new() };
        property
            .values
            .iter()
            .map(|value| match &value.object {
                Object::Literal(literal) => literal.clone(),
                Object::Entity(id) => id.as_str().into(),
            })
            .collect()
    }

    /// The label of `id`.
    #[track_caller]
    pub fn label(&self, id: &str) -> Option<String> {
        self.value(id, vocab::LABEL).and_then(|v| v.as_str().map(str::to_string))
    }

    /// What the graph answers about one entity: its facts with their sources,
    /// its relationships, and what is open against it.
    #[track_caller]
    pub fn show_entity(&self, id: &str) -> String {
        json(self.graph.entity(EntityRequest { id: id.into(), ..Default::default() }).unwrap_or_else(|e| panic!("{id}: {e}")))
    }

    /// What the graph answers about several entities and what relates them.
    #[track_caller]
    pub fn show_context(&self, ids: &[&str]) -> String {
        let request = ContextRequest { ids: ids.iter().map(|id| id.to_string()).collect(), ..Default::default() };
        json(self.graph.context(request).unwrap_or_else(|e| panic!("{ids:?}: {e}")))
    }

    /// What a search for `query` finds.
    #[track_caller]
    pub fn show_search(&self, query: &str) -> String {
        json(self.graph.search(SearchRequest { query: query.into(), ..Default::default() }).unwrap_or_else(|e| panic!("{query}: {e}")))
    }

    /// The kinds of thing the graph holds.
    #[track_caller]
    pub fn show_overview(&self) -> String {
        json(self.graph.overview(OverviewRequest::default()).unwrap_or_else(|e| panic!("overview: {e}")))
    }

    /// The digest an agent is given before it asks anything.
    #[track_caller]
    pub fn show_digest(&self) -> String {
        self.graph.digest(&DigestOptions::default()).unwrap_or_else(|e| panic!("digest: {e}"))
    }

    /// The wiki's pages: path → contents.
    #[track_caller]
    pub fn wiki(&self) -> BTreeMap<String, String> {
        self.graph.wiki_pages().unwrap_or_else(|e| panic!("wiki: {e}"))
    }

    /// One page of the wiki. Panics, listing the pages, if there is none at `path`.
    #[track_caller]
    pub fn show_wiki_page(&self, path: &str) -> String {
        let mut pages = self.wiki();
        pages.remove(path).unwrap_or_else(|| panic!("the wiki has no page `{path}`; it has {:?}", pages.keys().collect::<Vec<_>>()))
    }

    /// Every page of the wiki, each under a line with its path.
    #[track_caller]
    pub fn show_wiki(&self) -> String {
        self.wiki().into_iter().map(|(path, page)| format!("===== {path}\n{page}")).collect::<Vec<_>>().join("\n")
    }
}
