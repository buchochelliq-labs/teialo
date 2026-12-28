//! Python bindings: the `teialo` package. A thin layer over
//! [`teialo_workspace::Graph`]: a request is the keyword arguments of a
//! method, read as the same request the MCP tools take, and an answer is
//! the answer's JSON as Python dicts and lists.

use std::collections::BTreeMap;
use std::sync::Arc;

use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple};
use serde_json::{Map, Value};
use teialo_core::{Authority, Claim, Layer, Object, Page, Provenance, Record, Source, SourceError, SourceInfo, Validity};
use teialo_workspace::digest::{DigestOptions, DigestStyle};
use teialo_workspace::graph::{Acceptance, ExportRequest, Grants, Graph as Inner, GraphError, LinkKind, TakeoutRequest};
use teialo_workspace::pack::{PackSource, PackText};
use teialo_workspace::{SyncOutcome, Workspace};

pyo3::create_exception!(_teialo, TeialoError, pyo3::exceptions::PyException, "A graph could not answer. `code` names the kind of error.");

fn graph_error(error: GraphError) -> PyErr {
    let (code, message) = (error.code(), error.to_string());
    Python::attach(|py| {
        let err = TeialoError::new_err(message);
        let _ = err.value(py).setattr("code", code);
        err
    })
}

fn to_py<'py>(py: Python<'py>, value: &Value) -> PyResult<Bound<'py, PyAny>> {
    Ok(match value {
        Value::Null => py.None().into_bound(py),
        Value::Bool(b) => PyBool::new(py, *b).to_owned().into_any(),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => i.into_pyobject(py)?.into_any(),
            (_, Some(u), _) => u.into_pyobject(py)?.into_any(),
            (_, _, f) => PyFloat::new(py, f.unwrap_or(f64::NAN)).into_any(),
        },
        Value::String(s) => PyString::new(py, s).into_any(),
        Value::Array(items) => {
            let list = PyList::empty(py);
            for item in items {
                list.append(to_py(py, item)?)?;
            }
            list.into_any()
        }
        Value::Object(fields) => {
            let dict = PyDict::new(py);
            for (key, item) in fields {
                dict.set_item(key, to_py(py, item)?)?;
            }
            dict.into_any()
        }
    })
}

fn answer<'py, T: serde::Serialize>(py: Python<'py>, answer: &T) -> PyResult<Bound<'py, PyAny>> {
    let value = serde_json::to_value(answer).map_err(|e| PyValueError::new_err(e.to_string()))?;
    to_py(py, &value)
}

fn from_py(value: &Bound<'_, PyAny>) -> PyResult<Value> {
    if value.is_none() {
        Ok(Value::Null)
    } else if let Ok(b) = value.cast::<PyBool>() {
        Ok(Value::Bool(b.is_true()))
    } else if value.is_instance_of::<PyInt>() {
        Ok(match value.extract::<i64>() {
            Ok(i) => i.into(),
            Err(_) => value.extract::<u64>()?.into(),
        })
    } else if value.is_instance_of::<PyFloat>() {
        let f = value.extract::<f64>()?;
        serde_json::Number::from_f64(f).map(Value::Number).ok_or_else(|| PyValueError::new_err("a number that is not finite cannot be a fact's value"))
    } else if let Ok(s) = value.cast::<PyString>() {
        Ok(Value::String(s.to_string()))
    } else if let Ok(dict) = value.cast::<PyDict>() {
        let mut fields = Map::new();
        for (key, item) in dict.iter() {
            let key = key.cast::<PyString>().map_err(|_| PyTypeError::new_err("a dict's keys must be str"))?.to_string();
            fields.insert(key, from_py(&item)?);
        }
        Ok(Value::Object(fields))
    } else if value.is_instance_of::<PyList>() || value.is_instance_of::<PyTuple>() {
        value.try_iter()?.map(|item| from_py(&item?)).collect::<PyResult<Vec<_>>>().map(Value::Array)
    } else {
        Err(PyTypeError::new_err(format!("{} cannot be given to Teialo: use None, bool, int, float, str, list or dict", value.get_type().name()?)))
    }
}

/// The request `T` from a method's arguments, leaving out those not given.
fn request<T: serde::de::DeserializeOwned>(given: impl IntoIterator<Item = (&'static str, Option<Value>)>) -> PyResult<T> {
    let fields: Map<String, Value> = given.into_iter().filter_map(|(name, value)| Some((name.to_string(), value?))).collect();
    serde_json::from_value(Value::Object(fields)).map_err(|e| PyValueError::new_err(e.to_string()))
}

fn text(value: Option<String>) -> Option<Value> {
    value.map(Value::String)
}

fn number(value: Option<u32>) -> Option<Value> {
    value.map(Value::from)
}

fn named<T: serde::de::DeserializeOwned>(what: &str, name: &str) -> PyResult<T> {
    serde_json::from_value(Value::String(name.to_string())).map_err(|_| PyValueError::new_err(format!("`{name}` is not {what}")))
}

/// A claim from a dict: `subject`, `predicate`, and `value` (a literal) or
/// `entity` (the id it relates to); optionally `qualifiers`, `valid_from`,
/// `valid_until`, and its own `authority`, `rationale` and `locator`.
fn record(claim: &Bound<'_, PyAny>, info: &SourceInfo, authority: Authority) -> PyResult<Record> {
    let invalid = |message: String| PyValueError::new_err(format!("source `{}`: {message}", info.id));
    let fields = claim.cast::<PyDict>().map_err(|_| invalid("a claim is a dict with `subject`, `predicate` and `value` or `entity`".into()))?;
    let mut text = BTreeMap::new();
    let (mut object, mut qualifiers, mut own_authority) = (None, BTreeMap::new(), None);
    for (key, value) in fields.iter() {
        let key: String = key.extract()?;
        match key.as_str() {
            "subject" | "predicate" | "valid_from" | "valid_until" | "rationale" | "locator" => {
                if !value.is_none() {
                    text.insert(key.clone(), value.extract::<String>().map_err(|_| invalid(format!("a claim's `{key}` is a str")))?);
                }
            }
            "value" => object = Some(Object::Literal(from_py(&value)?)),
            "entity" => object = Some(Object::Entity(value.extract::<String>().map_err(|_| invalid("a claim's `entity` is the id of an entity".into()))?)),
            "qualifiers" => {
                let Value::Object(given) = from_py(&value)? else { return Err(invalid("a claim's `qualifiers` is a dict".into())) };
                qualifiers = given.into_iter().collect();
            }
            "authority" => own_authority = Some(named::<Authority>("an authority", &value.extract::<String>()?)?),
            other => return Err(invalid(format!("a claim has no `{other}`"))),
        }
    }
    if fields.contains("value")? && fields.contains("entity")? {
        return Err(invalid("a claim has a `value` or an `entity`, not both".into()));
    }
    let (Some(subject), Some(predicate), Some(object)) = (text.remove("subject"), text.remove("predicate"), object) else {
        return Err(invalid("a claim needs `subject`, `predicate` and `value` or `entity`".into()));
    };
    let mut claim = Claim::new(subject, predicate, object);
    claim.qualifiers = qualifiers;
    claim.valid = Validity { from: text.remove("valid_from"), until: text.remove("valid_until") };
    let mut provenance = Provenance::new(&info.id, info.layer, own_authority.unwrap_or(authority));
    provenance.rationale = text.remove("rationale");
    provenance.locator = text.remove("locator");
    Ok(Record { claim, provenance })
}

/// A source written in Python: an object with `id`, `layer`, and `fetch()`
/// that gives its claims. Read again at every sync.
struct PySource {
    info: SourceInfo,
    authority: Authority,
    source: Py<PyAny>,
}

impl Source for PySource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    fn fetch(&self, _cursor: Option<&str>) -> Result<Page, SourceError> {
        let failed = |message: String| SourceError::Unavailable { source_id: self.info.id.clone(), message };
        let records = Python::attach(|py| -> PyResult<Vec<Record>> {
            let claims = self.source.bind(py).call_method0("fetch")?;
            claims.try_iter()?.map(|claim| record(&claim?, &self.info, self.authority)).collect()
        })
        .map_err(|e| failed(e.to_string()))?;
        let version = format!("sha256:{}", teialo_core::digest::canonical_digest(&records));
        Ok(Page { records, version: Some(version), ..Page::default() })
    }
}

fn default_authority(layer: Layer) -> Authority {
    match layer {
        Layer::Central => Authority::Declared,
        Layer::Repository => Authority::Reviewed,
        Layer::Local => Authority::Inferred,
    }
}

/// The source a Python object stands for: a `Pack` (text or a directory), or
/// any object with `id`, `layer` and `fetch()`, such as `Claims`.
fn source(given: &Bound<'_, PyAny>) -> PyResult<Box<dyn Source>> {
    let text = |name: &str| -> PyResult<Option<String>> {
        match given.getattr(name) {
            Ok(value) if !value.is_none() => Ok(Some(value.str()?.to_string())),
            _ => Ok(None),
        }
    };
    let id = text("id")?.ok_or_else(|| PyTypeError::new_err("a source has an `id`"))?;
    let layer: Layer =
        named("a layer (central, repository or local)", &text("layer")?.ok_or_else(|| PyTypeError::new_err(format!("source `{id}` has no `layer`")))?)?;
    let authority = text("authority")?.map(|a| named::<Authority>("an authority", &a)).transpose()?;
    if let Some(yaml) = text("_pack_yaml")? {
        let pack = PackText::new(&id, layer).file(format!("{id}.yaml"), yaml);
        return Ok(Box::new(match authority {
            Some(authority) => pack.authority(authority),
            None => pack,
        }));
    }
    if let Some(path) = text("_pack_path")? {
        if authority.is_some() {
            return Err(PyTypeError::new_err(format!("pack `{id}` is a directory: its `pack.toml` gives its authority, not `authority=`")));
        }
        return Ok(Box::new(PackSource::new(&id, layer, path)));
    }
    if !given.hasattr("fetch")? {
        return Err(PyTypeError::new_err(format!("source `{id}` has no `fetch()`")));
    }
    let kind = text("kind")?.unwrap_or_else(|| "python".into());
    Ok(Box::new(PySource {
        info: SourceInfo { id, kind, layer },
        authority: authority.unwrap_or_else(|| default_authority(layer)),
        source: given.clone().unbind(),
    }))
}

struct Boxed(Box<dyn Source>);

impl Source for Boxed {
    fn info(&self) -> SourceInfo {
        self.0.info()
    }

    fn fetch(&self, cursor: Option<&str>) -> Result<Page, SourceError> {
        self.0.fetch(cursor)
    }
}

/// A graph: sources and the facts synced from them, ready to answer.
#[pyclass(module = "teialo._teialo", frozen)]
struct Graph {
    inner: Arc<Inner>,
}

impl Graph {
    /// Run `ask` without holding Python's lock, so other threads run and a
    /// source written in Python can be called.
    fn ask<T: Send>(&self, py: Python<'_>, ask: impl FnOnce(&Inner) -> Result<T, GraphError> + Send) -> PyResult<T> {
        let inner = self.inner.clone();
        py.detach(move || ask(&inner)).map_err(graph_error)
    }

    fn sync_now(&self, py: Python<'_>) -> PyResult<Vec<teialo_workspace::SyncReport>> {
        self.ask(py, |graph| graph.sync(&Default::default()))
    }
}

#[pymethods]
impl Graph {
    /// A graph in memory from `sources`, synced unless `sync` is false.
    /// `priority` lists source ids, the one that wins a disagreement first:
    /// by default the order of `sources`. `now` fixes the graph's clock
    /// (RFC 3339), for tests. `meanings` says what a word with several meanings
    /// means to this team: word id → meaning id.
    #[new]
    #[pyo3(signature = (sources, *, priority=None, now=None, sync=true, meanings=None))]
    fn new(
        py: Python<'_>,
        sources: &Bound<'_, PyAny>,
        priority: Option<Vec<String>>,
        now: Option<String>,
        sync: bool,
        meanings: Option<BTreeMap<String, String>>,
    ) -> PyResult<Self> {
        let mut builder = Inner::builder();
        for (word, meaning) in meanings.unwrap_or_default() {
            builder = builder.meaning(word, meaning);
        }
        let mut order = Vec::new();
        for given in sources.try_iter()? {
            let source = source(&given?)?;
            order.push(source.info().id);
            builder = builder.source(Boxed(source));
        }
        if let Some(now) = now {
            builder = builder.at(now);
        }
        let graph = Self { inner: Arc::new(builder.priority(priority.unwrap_or(order)).build().map_err(graph_error)?) };
        if sync {
            for report in graph.sync_now(py)? {
                if let SyncOutcome::Failed { error, .. } = report.outcome {
                    return Err(graph_error(GraphError::Config(format!("source `{}`: {error}", report.source_id))));
                }
            }
        }
        Ok(graph)
    }

    /// The workspace in the directory `path` (with `teialo.toml`), as the
    /// `teialo` command reads it. Its records are in `.teialo/store.db`.
    #[staticmethod]
    fn open(py: Python<'_>, path: std::path::PathBuf) -> PyResult<Self> {
        let inner = py.detach(move || Inner::open(Workspace::load(&path).map_err(|e| GraphError::Config(e.to_string()))?)).map_err(graph_error)?;
        Ok(Self { inner: Arc::new(inner) })
    }

    /// Read every source again. One report per source; a source that failed
    /// keeps the facts it had.
    fn sync<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        answer(py, &self.sync_now(py)?)
    }

    /// The same graph as a reader may see it: one who holds `scopes` sees a
    /// fact when they hold every scope it names.
    fn for_reader(&self, scopes: Vec<String>) -> Self {
        Self { inner: Arc::new(self.inner.for_reader(Grants::new(scopes))) }
    }

    /// How many facts this reader may not see.
    fn withheld(&self, py: Python<'_>) -> PyResult<usize> {
        self.ask(py, |graph| graph.withheld())
    }

    fn status<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        answer(py, &self.ask(py, |graph| graph.status())?)
    }

    /// The kinds of thing the graph holds, for when a search finds nothing.
    #[pyo3(signature = (*, max_chars=None))]
    fn overview<'py>(&self, py: Python<'py>, max_chars: Option<u32>) -> PyResult<Bound<'py, PyAny>> {
        let req = request([("max_chars", number(max_chars))])?;
        answer(py, &self.ask(py, |graph| graph.overview(req))?)
    }

    #[pyo3(signature = (query, *, entity_type=None, limit=None))]
    fn search<'py>(&self, py: Python<'py>, query: String, entity_type: Option<String>, limit: Option<u32>) -> PyResult<Bound<'py, PyAny>> {
        let req = request([("query", text(Some(query))), ("entity_type", text(entity_type)), ("limit", number(limit))])?;
        answer(py, &self.ask(py, |graph| graph.search(req))?)
    }

    /// One entity: its facts with their sources, and what is open against it.
    #[pyo3(signature = (id, *, as_of=None, detail=None, include=None, response_format=None))]
    fn entity<'py>(
        &self,
        py: Python<'py>,
        id: String,
        as_of: Option<String>,
        detail: Option<String>,
        include: Option<String>,
        response_format: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let req = request([
            ("id", text(Some(id))),
            ("as_of", text(as_of)),
            ("detail", text(detail)),
            ("include", text(include)),
            ("response_format", text(response_format)),
        ])?;
        answer(py, &self.ask(py, |graph| graph.entity(req))?)
    }

    /// Several entities and what relates them, within a budget of characters.
    #[pyo3(signature = (ids, *, terms=None, depth=None, max_chars=None, include=None, known_issues=None, response_format=None))]
    #[allow(clippy::too_many_arguments)]
    fn context<'py>(
        &self,
        py: Python<'py>,
        ids: Vec<String>,
        terms: Option<Vec<String>>,
        depth: Option<u32>,
        max_chars: Option<u32>,
        include: Option<String>,
        known_issues: Option<String>,
        response_format: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let req = request([
            ("ids", Some(ids.into())),
            ("terms", terms.map(Value::from)),
            ("depth", number(depth)),
            ("max_chars", number(max_chars)),
            ("include", text(include)),
            ("known_issues", text(known_issues)),
            ("response_format", text(response_format)),
        ])?;
        answer(py, &self.ask(py, |graph| graph.context(req))?)
    }

    /// How two entities are related: the shortest chains of relationships
    /// from `start` to `end`.
    #[pyo3(signature = (start, end, *, max_hops=None))]
    fn path<'py>(&self, py: Python<'py>, start: String, end: String, max_hops: Option<u32>) -> PyResult<Bound<'py, PyAny>> {
        let req = request([("from", text(Some(start))), ("to", text(Some(end))), ("max_hops", number(max_hops))])?;
        answer(py, &self.ask(py, |graph| graph.path(req))?)
    }

    /// The resolved view of an entity, with every source of every value, or
    /// `None` if nothing is known about it.
    #[pyo3(signature = (id, *, as_of=None))]
    fn view<'py>(&self, py: Python<'py>, id: String, as_of: Option<String>) -> PyResult<Bound<'py, PyAny>> {
        answer(py, &self.ask(py, move |graph| graph.view(&id, as_of))?)
    }

    /// Every value that holds for `predicate` of `id`: a literal as it is, a
    /// relationship as the entity's id.
    fn values<'py>(&self, py: Python<'py>, id: String, predicate: String) -> PyResult<Bound<'py, PyAny>> {
        let view = self.ask(py, move |graph| graph.view(&id, None))?;
        let values: Vec<Value> = view
            .as_ref()
            .and_then(|view| view.property(&predicate))
            .map(|property| {
                property
                    .values
                    .iter()
                    .map(|value| match &value.object {
                        Object::Literal(literal) => literal.clone(),
                        Object::Entity(id) => id.as_str().into(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        to_py(py, &Value::Array(values))
    }

    /// The value that holds for `predicate` of `id`, or `None`.
    fn value<'py>(&self, py: Python<'py>, id: String, predicate: String) -> PyResult<Bound<'py, PyAny>> {
        let values = self.values(py, id, predicate)?;
        Ok(match values.cast::<PyList>()?.iter().next() {
            Some(first) => first,
            None => py.None().into_bound(py),
        })
    }

    #[pyo3(signature = (id, *, depth=1, max_edges=200))]
    fn neighbors<'py>(&self, py: Python<'py>, id: String, depth: usize, max_edges: usize) -> PyResult<Bound<'py, PyAny>> {
        answer(py, &self.ask(py, move |graph| graph.neighbors(&id, depth, max_edges))?)
    }

    /// The digest an agent is given before it asks anything, as Markdown.
    #[pyo3(signature = (*, style="full", max_chars=None, fixed_issues=false, expand_for=None))]
    fn digest(&self, py: Python<'_>, style: &str, max_chars: Option<usize>, fixed_issues: bool, expand_for: Option<String>) -> PyResult<String> {
        let style = match style {
            "full" => DigestStyle::Full,
            "index" => DigestStyle::Index,
            other => return Err(PyValueError::new_err(format!("`{other}` is not a digest style: use full or index"))),
        };
        let mut options = DigestOptions { style, fixed_issues, expand_for, ..Default::default() };
        if let Some(max_chars) = max_chars {
            options.max_chars = max_chars;
        }
        self.ask(py, move |graph| graph.digest(&options))
    }

    /// The wiki's pages: path to contents.
    fn wiki_pages(&self, py: Python<'_>) -> PyResult<BTreeMap<String, String>> {
        self.ask(py, |graph| graph.wiki_pages())
    }

    /// The graph as JSON-LD, for tools that know nothing of Teialo. Facts that
    /// a scope limits are left out.
    #[pyo3(signature = (*, sources=None, base=None))]
    fn export_jsonld(&self, py: Python<'_>, sources: Option<Vec<String>>, base: Option<String>) -> PyResult<String> {
        self.ask(py, move |graph| {
            let mut out = Vec::new();
            graph.export_jsonld(&ExportRequest { sources, base }, &mut out)?;
            Ok(String::from_utf8(out).expect("JSON is UTF-8"))
        })
    }

    /// The glossary as SKOS in Turtle, and what SKOS has no way to say. Facts
    /// that a scope limits are left out.
    #[pyo3(signature = (*, sources=None, base=None))]
    fn export_skos<'py>(&self, py: Python<'py>, sources: Option<Vec<String>>, base: Option<String>) -> PyResult<(String, Bound<'py, PyAny>)> {
        let (text, report) = self.ask(py, move |graph| {
            let mut out = Vec::new();
            let report = graph.export_skos(&ExportRequest { sources, base }, &mut out)?;
            Ok((String::from_utf8(out).expect("Turtle is UTF-8"), report))
        })?;
        Ok((text, answer(py, &report)?))
    }

    /// The catalogs and datasets as DCAT 3 in Turtle, and what DCAT has no way
    /// to say. Facts that a scope limits are left out.
    #[pyo3(signature = (*, sources=None, base=None))]
    fn export_dcat<'py>(&self, py: Python<'py>, sources: Option<Vec<String>>, base: Option<String>) -> PyResult<(String, Bound<'py, PyAny>)> {
        let (text, report) = self.ask(py, move |graph| {
            let mut out = Vec::new();
            let report = graph.export_dcat(&ExportRequest { sources, base }, &mut out)?;
            Ok((String::from_utf8(out).expect("Turtle is UTF-8"), report))
        })?;
        Ok((text, answer(py, &report)?))
    }

    /// The links between terms of different glossaries as SSSOM, a table with
    /// tabs, and what was left out.
    #[pyo3(signature = (*, sources=None, base=None))]
    fn export_sssom<'py>(&self, py: Python<'py>, sources: Option<Vec<String>>, base: Option<String>) -> PyResult<(String, Bound<'py, PyAny>)> {
        let (text, report) = self.ask(py, move |graph| {
            let mut out = Vec::new();
            let report = graph.export_sssom(&ExportRequest { sources, base }, &mut out)?;
            Ok((String::from_utf8(out).expect("SSSOM is UTF-8"), report))
        })?;
        Ok((text, answer(py, &report)?))
    }

    /// A start on a data contract as ODCS in YAML, and what a person still has
    /// to add to it. `about` names tables, or what tables are part of.
    #[pyo3(signature = (about=vec![], *, sources=None, base=None))]
    fn export_odcs<'py>(
        &self,
        py: Python<'py>,
        about: Vec<String>,
        sources: Option<Vec<String>>,
        base: Option<String>,
    ) -> PyResult<(String, Bound<'py, PyAny>)> {
        let (text, report) = self.ask(py, move |graph| {
            let mut out = Vec::new();
            let report = graph.export_odcs(&ExportRequest { sources, base }, &about, &mut out)?;
            Ok((String::from_utf8(out).expect("YAML is UTF-8"), report))
        })?;
        Ok((text, answer(py, &report)?))
    }

    /// Everything in one new folder: every fact, the team's choices, and files
    /// for other tools. Gives what each file holds and cannot say. Facts that a
    /// scope limits are named, and left out unless `include_restricted`.
    #[pyo3(signature = (folder, *, include_restricted=false, base=None))]
    fn take_out<'py>(&self, py: Python<'py>, folder: std::path::PathBuf, include_restricted: bool, base: Option<String>) -> PyResult<Bound<'py, PyAny>> {
        let plan = self.ask(py, move |graph| {
            let plan = graph.plan_takeout(&TakeoutRequest { restricted: include_restricted, base })?;
            plan.write(&folder).map_err(|e| GraphError::Config(e.to_string()))?;
            Ok(plan)
        })?;
        answer(py, &plan)
    }

    /// Put what `take_out` wrote to `folder` into `root`, a new workspace, and
    /// open it. It gives the same answers.
    #[staticmethod]
    fn restore(py: Python<'_>, folder: std::path::PathBuf, root: std::path::PathBuf) -> PyResult<Self> {
        let to = root.clone();
        py.detach(move || teialo_workspace::takeout::restore(&folder, &to).map_err(|e| GraphError::Config(e.to_string()))).map_err(graph_error)?;
        Self::open(py, root)
    }

    /// Ask for a fact to be recorded. It is pending until a person accepts it.
    #[pyo3(signature = (subject, predicate, *, rationale, value=None, entity=None, qualifiers=None, valid_from=None, valid_until=None, evidence=None))]
    #[allow(clippy::too_many_arguments)]
    fn propose<'py>(
        &self,
        py: Python<'py>,
        subject: String,
        predicate: String,
        rationale: String,
        value: Option<&Bound<'py, PyAny>>,
        entity: Option<String>,
        qualifiers: Option<&Bound<'py, PyDict>>,
        valid_from: Option<String>,
        valid_until: Option<String>,
        evidence: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let object = match (value, entity) {
            (Some(value), None) => serde_json::json!({ "literal": from_py(value)? }),
            (None, Some(entity)) => serde_json::json!({ "entity": entity }),
            _ => return Err(PyTypeError::new_err("a proposal has a `value` or an `entity`")),
        };
        let valid: Map<String, Value> =
            [("from", valid_from), ("until", valid_until)].into_iter().filter_map(|(k, v)| Some((k.to_string(), v?.into()))).collect();
        let req = request([
            ("subject", text(Some(subject))),
            ("predicate", text(Some(predicate))),
            ("rationale", text(Some(rationale))),
            ("object", Some(object)),
            ("qualifiers", qualifiers.map(|q| from_py(q.as_any())).transpose()?),
            ("valid", (!valid.is_empty()).then_some(Value::Object(valid))),
            ("evidence", evidence.map(from_py).transpose()?),
        ])?;
        answer(py, &self.ask(py, |graph| graph.propose(req))?)
    }

    /// The proposals waiting for a person's decision.
    fn pending_proposals<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let pending = self.ask(py, |graph| graph.pending_proposals())?;
        let list = PyList::empty(py);
        for proposal in pending {
            let dict = PyDict::new(py);
            dict.set_item("digest", proposal.digest)?;
            dict.set_item("request", answer(py, &proposal.request)?)?;
            dict.set_item("current", proposal.current)?;
            dict.set_item("warnings", proposal.warnings)?;
            dict.set_item("code", answer(py, &proposal.code)?)?;
            dict.set_item("link", answer(py, &proposal.link)?)?;
            list.append(dict)?;
        }
        Ok(list.into_any())
    }

    /// Accept a proposal as `accepted_by`, with the `value` they corrected it
    /// to, if any. For a link between two terms, `link` is what they said it is
    /// (`same`, `close`, `broader`, `narrower` or `related`), and `seen` the ids
    /// of every term they were shown that would then mean the same. Gives the
    /// file it was written to.
    #[pyo3(signature = (digest, accepted_by, *, value=None, link=None, seen=None))]
    fn accept_proposal(
        &self,
        py: Python<'_>,
        digest: String,
        accepted_by: String,
        value: Option<String>,
        link: Option<String>,
        seen: Option<Vec<String>>,
    ) -> PyResult<String> {
        let link = link.map(|kind| {
            LinkKind::ALL
                .into_iter()
                .find(|k| serde_json::to_value(k).is_ok_and(|v| v == kind.as_str()))
                .ok_or_else(|| pyo3::exceptions::PyValueError::new_err(format!("`{kind}` is no kind of link: use same, close, broader, narrower or related")))
        });
        let link = link.transpose()?;
        self.ask(py, move |graph| graph.accept_as(&digest, &accepted_by, &Acceptance { value: value.as_deref(), link, seen: seen.as_deref() }))
    }

    /// Every link between terms of different glossaries, with who made it and
    /// why, and whether each term is still described by a source.
    fn links<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        answer(py, &self.ask(py, |graph| graph.links())?)
    }

    /// Propose links between terms of different glossaries that share a name,
    /// for a person to decide. Gives their digests.
    fn suggest_links(&self, py: Python<'_>) -> PyResult<Vec<String>> {
        Ok(self.ask(py, |graph| graph.suggest_links())?.proposals)
    }

    /// The words teams count differently: what each means here, why, and every
    /// other meaning.
    fn meanings<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        answer(py, &self.ask(py, |graph| graph.meanings())?)
    }

    /// Say what `word` means to this team, in the workspace's pack; `None`
    /// goes back to the shared default. Returns the file that changed.
    #[pyo3(signature = (word, meaning))]
    fn choose_meaning(&self, py: Python<'_>, word: String, meaning: Option<String>) -> PyResult<String> {
        self.ask(py, |graph| graph.choose_meaning(&word, meaning.as_deref()))
    }

    /// The recorded facts that cite code, and what became of that code.
    fn cited<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        answer(py, &self.ask(py, |graph| graph.cited())?)
    }

    /// `by` looked at the code of the fact `id` again, and it still holds.
    /// `lines` says where the code is now, if not on the lines it was on.
    #[pyo3(signature = (id, by, *, lines=None))]
    fn confirm_cited(&self, py: Python<'_>, id: String, by: String, lines: Option<String>) -> PyResult<String> {
        self.ask(py, move |graph| graph.confirm_cited(&id, &by, lines.as_deref()))
    }

    fn reject_proposal(&self, py: Python<'_>, digest: String) -> PyResult<()> {
        self.ask(py, move |graph| graph.reject_proposal(&digest))
    }
}

#[pymodule]
fn _teialo(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<Graph>()?;
    module.add("TeialoError", module.py().get_type::<TeialoError>())?;
    module.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
