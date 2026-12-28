//! `teialo app`: the graph in the person's browser.
//!
//! A small server on this machine and one page. The page asks for everything
//! it shows, so it holds no list of types, predicates or questions: a new kind
//! of thing has a page as soon as there is a fact about it.
//!
//! The server listens on the loopback address only. Another program or web
//! page on this machine could still send it requests, so every question needs
//! the key that is in the address `teialo app` prints, and a request must name
//! the server as that address does.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock};

use anyhow::{Context, Result};
use axum::extract::{DefaultBodyLimit, Query, Request, State};
use axum::http::{HeaderName, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value as Json_, json};
use teialo_core::{ConflictStatus, EntityView, Object, Provenance, Value, vocab};
use teialo_store::Store;
use teialo_workspace::behaviours::{Behaviours, Place, is_schema_entry};
use teialo_workspace::graph::{Acceptance, GraphError, NewFact, SearchRequest, instruction_like};
use teialo_workspace::layouts::{self, Layout};
use teialo_workspace::links::{self, LinkKind, Links};
use teialo_workspace::meanings::{Choice, Meanings};
use teialo_workspace::{Graph, SyncOptions, Workspace, add, compact, feedback, sharing};

use crate::{share, ui};

const KEY_HEADER: &str = "x-teialo-key";
/// Rows of a paste, not files.
const MAX_BODY: usize = 4 * 1024 * 1024;
const POLICY: &str =
    "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

struct App {
    /// Another one after a source is borrowed: the settings changed.
    graph: RwLock<Arc<Graph>>,
    /// Who uses it, recorded with what they add and accept.
    by: String,
    key: String,
    /// The `Host` values a request may have.
    hosts: Vec<String>,
}

impl App {
    fn graph(&self) -> Arc<Graph> {
        self.graph.read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }
}

type Shared = State<Arc<App>>;

/// Serve until the person stops the command.
pub async fn serve(graph: Graph, by: String, port: u16, open: bool) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.with_context(|| format!("cannot listen on port {port}"))?;
    let port = listener.local_addr()?.port();
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("no random key: {e}"))?;
    let key: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let url = format!("http://127.0.0.1:{port}/#key={key}");
    ui::line("green", "✓", &format!("Teialo is open at {url}"), &format!("Teialo is open at {url}"));
    ui::line("dim", "·", "Only this machine can reach it, with this address. Press Ctrl+C to stop.", "Press Ctrl+C to stop.");
    if open && let Err(error) = browse(&url) {
        ui::warning(&format!("could not open a browser ({error}); open the address yourself"));
    }
    axum::serve(listener, router(graph, by, key, port)).await?;
    Ok(())
}

fn browse(url: &str) -> std::io::Result<()> {
    let (program, args): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &[])
    } else if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else {
        ("xdg-open", &[])
    };
    let quiet = std::process::Stdio::null;
    std::process::Command::new(program).args(args).arg(url).stdin(quiet()).stdout(quiet()).stderr(quiet()).spawn().map(drop)
}

fn router(graph: Graph, by: String, key: String, port: u16) -> Router {
    let app = Arc::new(App { graph: RwLock::new(Arc::new(graph)), by, key, hosts: vec![format!("127.0.0.1:{port}"), format!("localhost:{port}")] });
    let api = Router::new()
        .route("/home", get(home))
        .route("/search", get(search))
        .route("/thing", get(thing))
        .route("/plan", post(plan))
        .route("/add", post(add_facts))
        .route("/remove", post(remove))
        .route("/layout", post(set_layout))
        .route("/meaning", post(choose_meaning))
        .route("/proposals", get(proposals))
        .route("/decide", post(decide))
        .route("/links", get(links))
        .route("/suggest-links", post(suggest_links))
        .route("/cited", get(cited))
        .route("/confirm", post(confirm))
        .route("/sync", post(sync))
        .route("/teams", get(teams))
        .route("/publish", post(publish))
        .route("/borrow", post(borrow))
        .route("/judge", post(judge))
        .route("/rate", post(rate))
        .route("/send", post(send))
        .layer(middleware::from_fn_with_state(app.clone(), with_key));
    let file = |kind: &'static str, body: &'static str| get(move || async move { ([(header::CONTENT_TYPE, kind)], body) });
    Router::new()
        .route("/", file("text/html; charset=utf-8", include_str!("app.html")))
        .route("/app.css", file("text/css; charset=utf-8", include_str!("app.css")))
        .route("/app.js", file("text/javascript; charset=utf-8", include_str!("app.js")))
        .nest("/api", api)
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

/// A page elsewhere can point its own name at this machine; its requests carry
/// that name, and are refused.
async fn guard(State(app): Shared, request: Request, next: Next) -> Response {
    let host = request.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or_default();
    let mut response = if app.hosts.iter().any(|h| h == host) { next.run(request).await } else { refuse(StatusCode::FORBIDDEN, "unknown host") };
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, POLICY),
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (HeaderName::from_static("cross-origin-resource-policy"), "same-origin"),
    ] {
        headers.insert(name, value.parse().expect("a header value"));
    }
    response
}

async fn with_key(State(app): Shared, request: Request, next: Next) -> Response {
    let given = request.headers().get(KEY_HEADER).map(|h| h.as_bytes()).unwrap_or_default();
    // Every byte is compared, so the time taken says nothing about the key.
    let same = given.len() == app.key.len() && given.iter().zip(app.key.as_bytes()).fold(0, |all, (a, b)| all | (a ^ b)) == 0;
    if same { next.run(request).await } else { refuse(StatusCode::UNAUTHORIZED, "This page needs the address that `teialo app` printed.") }
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// The graph's calls block, so they run away from the server's own threads.
async fn answer(app: Arc<App>, f: impl FnOnce(&App) -> Result<Json_, GraphError> + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(move || f(&app)).await {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(error)) => {
            let status = match error.code() {
                "invalid_request" | "config" => StatusCode::BAD_REQUEST,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            refuse(status, &error.to_string())
        }
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "Teialo failed to answer. The terminal has the details."),
    }
}

/// `owned_by` → `owned by`, for a predicate without a label.
fn plain(predicate: &str) -> String {
    compact::predicate(predicate).replace('_', " ")
}

/// A thing's or a predicate's name. A thing without one that is an address, as
/// in a link to another glossary, goes by the whole of it.
fn called(view: &EntityView) -> String {
    let whole = view.id.contains("://") && !is_schema_entry(view);
    view.text(vocab::LABEL).map(str::to_string).unwrap_or_else(|| if whole { view.id.clone() } else { plain(&view.id) })
}

/// Everything there is to look up, and the names to look it up by.
async fn home(State(app): Shared) -> Response {
    answer(app, |app| {
        app.graph().read(|ws, store| {
            let (schema, resolver) = (ws.schema(store)?, ws.resolver(Some(ws.now())));
            let behaviours = Behaviours::load(ws, store)?;
            let mut labels: BTreeMap<String, String> = BTreeMap::new();
            let mut predicates: BTreeSet<String> = BTreeSet::new();
            let mut declared_types = BTreeSet::new();
            let mut things = Vec::new();
            // Type → where the packs list it, how many there are, and what is said about them.
            let mut kinds: BTreeMap<String, (Place, usize, BTreeSet<String>)> = BTreeMap::new();
            for id in store.subjects()? {
                let view = resolver.resolve_entity(&id, &store.records_about(&id)?, &schema);
                let types = view.entities(vocab::TYPE);
                let label = view.text(vocab::LABEL).map(str::to_string);
                if is_schema_entry(&view) {
                    if types.contains(&vocab::PREDICATE_TYPE) {
                        predicates.insert(id.clone());
                    }
                    if types.contains(&vocab::TYPE_TYPE) {
                        declared_types.insert(id.clone());
                    }
                    labels.extend(label.map(|label| (id, label)));
                    continue;
                }
                let said = view.properties.iter().map(|p| p.predicate.clone()).filter(|p| !p.starts_with("onto:"));
                predicates.extend(said.clone());
                // A part, such as a column, is on the page of what it is part of.
                if vocab::whole(&id).is_some() {
                    continue;
                }
                for kind in if types.is_empty() { vec![""] } else { types.clone() } {
                    let place = behaviours.place(&id, &[kind], true);
                    let entry = kinds.entry(kind.to_string()).or_insert((place, 0, BTreeSet::new()));
                    entry.1 += 1;
                    entry.2.extend(said.clone());
                }
                let summary = view.text(vocab::DEFINITION).map(|d| compact::clip(d, 160));
                things.push(json!({ "id": id, "label": label.unwrap_or_else(|| id.clone()), "types": types, "about": summary, "disputed": view.has_unresolved_conflict() }));
            }
            let linkable = !Links::load(store, &behaviours, &ws.now())?.kinds().is_empty();
            let name = |id: &str| labels.get(id).cloned().unwrap_or_else(|| plain(id));
            let mut listed: Vec<_> = kinds.into_iter().collect();
            listed.sort_by(|(a, (pa, ..)), (b, (pb, ..))| (a.is_empty(), pa, name(a)).cmp(&(b.is_empty(), pb, name(b))));
            let types: Vec<_> = listed
                .into_iter()
                .map(|(id, (_, count, said))| json!({ "id": id, "label": if id.is_empty() { "No kind yet".into() } else { name(&id) }, "count": count, "predicates": said }))
                .collect();
            let status = json!({
                "sources": store.sources()?,
                "disabled": ws.disabled,
                "priority": ws.config.resolution.priority,
            });
            let team = ws.root.canonicalize().ok().and_then(|root| root.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
            Ok(json!({
                "team": team,
                // What the other teams call this one, once it has a name.
                "teams": sharing::Team::of(ws).ok().map(|t| t.name),
                "by": app.by,
                "types": types,
                "all_types": declared_types.iter().map(|id| name(id)).collect::<Vec<_>>(),
                "things": things,
                "predicates": predicates.iter().map(|id| json!({ "id": id, "label": name(id) })).collect::<Vec<_>>(),
                "layouts": layouts::load(ws)?,
                "pending": store.proposals(Some(teialo_store::ProposalStatus::Pending))?.len(),
                "linkable": linkable, "writes_to": ws.proposal_target().ok().map(|(source, dir)| json!({ "source": source.id, "dir": dir.strip_prefix(&ws.root).unwrap_or(&dir) })),
                "status": status,
            }))
        })
    })
    .await
}

#[derive(Deserialize)]
struct Words {
    q: String,
}

async fn search(State(app): Shared, Query(words): Query<Words>) -> Response {
    answer(app, move |app| {
        let hits = app.graph().search(SearchRequest { query: words.q, limit: Some(50), ..Default::default() })?.hits;
        Ok(json!(hits.into_iter().map(|h| h.id).collect::<Vec<_>>()))
    })
    .await
}

#[derive(Deserialize)]
struct Id {
    id: String,
}

/// One thing: what is said about it, by whom, and what links to it.
async fn thing(State(app): Shared, Query(Id { id }): Query<Id>) -> Response {
    answer(app, move |app| {
        let view = app.graph().view(&id, None)?;
        // Without a team name there is no feedback, and that is no error here.
        let said: Vec<_> = [true, false].into_iter().filter_map(|own| app.graph().impact(own).ok()).flat_map(|i| i.facts).filter(|f| f.target.subject == id).collect();
        app.graph().read(|ws, store| {
            let label = |id: &str| -> Result<String, GraphError> {
                let records = store.records_about(id)?;
                let view = ws.resolver(Some(ws.now())).resolve_entity(id, &records, &Default::default());
                Ok(called(&view))
            };
            let own = ws.proposal_target().ok().map(|(source, _)| source.id.clone());
            let removable = |sources: &[Provenance]| {
                sources.iter().any(|p| Some(&p.source_id) == own.as_ref() && p.locator.as_deref().is_some_and(|l| l.strip_prefix(add::FILE).is_some_and(|rest| rest.starts_with('#'))))
            };
            let fact = |predicate: &str, value: &Value, state: &str| -> Result<Json_, GraphError> {
                let own = sharing::Team::of(ws).ok().map(|t| format!("{}/", t.id));
                let about = feedback::names(ws, &id, predicate, value).into_iter().map(|f| {
                    let teams = said.iter().find(|s| s.target.fact == f).map(|s| &s.teams);
                    json!({ "source": f.source, "claim": f.claim, "own": own.as_ref().is_some_and(|o| f.source.starts_with(o)), "teams": teams })
                });
                let entity = value.object.entity();
                let text = match entity {
                    Some(target) => label(target)?,
                    None => compact::object(&value.object),
                };
                Ok(json!({
                    "text": text,
                    "entity": entity,
                    "object": value.object,
                    "qualifiers": value.qualifiers,
                    "valid": value.valid,
                    "sources": value.sources.iter().map(|p| json!({ "source": p.source_id, "authority": p.authority, "by": p.attributed_to, "at": p.locator, "why": p.rationale, "borrowed": sharing::is_borrowed(&p.source_id) })).collect::<Vec<_>>(),
                    "state": state,
                    "instructions": instruction_like(&text),
                    "feedback": if state == "proposed" { Vec::new() } else { about.collect::<Vec<_>>() },
                    // The label and type that came with it are not facts of their own here.
                    "removable": state != "proposed" && removable(&value.sources),
                }))
            };
            let mut properties = Vec::new();
            for p in view.iter().flat_map(|v| &v.properties) {
                let mut facts = Vec::new();
                match &p.conflict {
                    Some(conflict) => {
                        for value in &conflict.candidates {
                            let state = match &conflict.status {
                                ConflictStatus::Unresolved => "disputed",
                                ConflictStatus::ResolvedByPriority { .. } if p.values.iter().any(|v| v.object == value.object) => "chosen",
                                ConflictStatus::ResolvedByPriority { .. } => "not_chosen",
                            };
                            facts.push(fact(&p.predicate, value, state)?);
                        }
                    }
                    None => {
                        for value in &p.values {
                            facts.push(fact(&p.predicate, value, "agreed")?);
                        }
                    }
                }
                for value in &p.pending {
                    facts.push(fact(&p.predicate, value, "proposed")?);
                }
                properties.push(json!({ "predicate": p.predicate, "label": label(&p.predicate)?, "facts": facts }));
            }
            let behaviours = Behaviours::load(ws, store)?;
            let words = Meanings::load(ws, store, &behaviours, &ws.now())?;
            let word = match words.words().get(&id) {
                Some(word) => {
                    let options = words.described(ws, store, &id)?.into_iter().map(|m| {
                        let counted = m.counted_by.iter().map(|by| Ok(json!({ "id": by, "label": label(by)? }))).collect::<Result<Vec<_>, GraphError>>()?;
                        let orders = m.definition.as_deref().is_some_and(instruction_like);
                        Ok(json!({ "id": m.id, "label": m.label.unwrap_or_else(|| plain(&m.id)), "about": m.definition, "instructions": orders, "counted_by": counted }))
                    });
                    let by = match &word.choice {
                        Choice::Team(_) => "team",
                        Choice::Shared(..) => "shared",
                        Choice::Unset(_) => "nobody",
                    };
                    json!({ "chosen": word.choice.meaning(), "by": by, "options": options.collect::<Result<Vec<_>, GraphError>>()? })
                }
                None => Json_::Null,
            };
            let meaning_of = words.words_of(&id).map(|w| Ok(json!({ "id": w, "label": label(w)? }))).collect::<Result<Vec<_>, GraphError>>()?;
            let known = Links::load(store, &behaviours, &ws.now())?;
            let linked = known.linked(ws, store, &id)?;
            let mut links = Vec::new();
            for edge in store.edges_at(&id, &ws.now())? {
                if edge.object == id && edge.subject != id && edge.predicate != vocab::TYPE && !behaviours.meanings().any(|m| m.of == edge.predicate) && known.kind_of(&edge.predicate).is_none() {
                    links.push(json!({ "id": edge.subject, "label": label(&edge.subject)?, "predicate": label(&edge.predicate)? }));
                }
            }
            let types: Vec<String> = view.iter().flat_map(|v| v.entities(vocab::TYPE)).map(str::to_string).collect();
            Ok(json!({ "id": id, "label": label(&id)?, "found": view.is_some(), "types": types, "properties": properties, "links": links, "linked": linked, "word": word, "meaning_of": meaning_of, "mixed": words.mixed([id.as_str()]) }))
        })
    })
    .await
}

async fn plan(State(app): Shared, Json(rows): Json<Vec<NewFact>>) -> Response {
    answer(app, move |app| Ok(json!(app.graph().plan_facts(&rows)?))).await
}

async fn add_facts(State(app): Shared, Json(rows): Json<Vec<NewFact>>) -> Response {
    answer(app, move |app| {
        let plan = app.graph().add_facts(&rows, &app.by)?;
        Ok(json!({ "added": plan.new_facts(), "first": plan.facts.first().map(|f| &f.thing) }))
    })
    .await
}

#[derive(Deserialize)]
struct Fact {
    subject: String,
    predicate: String,
    object: Object,
}

async fn remove(State(app): Shared, Json(fact): Json<Fact>) -> Response {
    answer(app, move |app| {
        app.graph().remove_fact(&fact.subject, &fact.predicate, &fact.object)?;
        Ok(json!({}))
    })
    .await
}

#[derive(Deserialize)]
struct Arrange {
    #[serde(rename = "type")]
    for_type: String,
    /// `None`: back to the standard page.
    layout: Option<Layout>,
}

async fn set_layout(State(app): Shared, Json(change): Json<Arrange>) -> Response {
    answer(app, move |app| {
        // Held so that two saves do not read the same file.
        app.graph().read(|ws, _| {
            match change.layout {
                Some(layout) if layout.for_type != change.for_type => return Err(GraphError::InvalidRequest("the layout is for another type".into())),
                Some(layout) => layouts::save(ws, layout)?,
                None => layouts::reset(ws, &change.for_type)?,
            }
            Ok(json!({}))
        })
    })
    .await
}

#[derive(Deserialize)]
struct Chosen {
    word: String,
    /// `None`: back to the shared default.
    meaning: Option<String>,
}

async fn choose_meaning(State(app): Shared, Json(chosen): Json<Chosen>) -> Response {
    answer(app, move |app| {
        app.graph().choose_meaning(&chosen.word, chosen.meaning.as_deref())?;
        Ok(json!({}))
    })
    .await
}

/// What `id` is called.
fn label(ws: &Workspace, store: &dyn Store, id: &str) -> Result<String, GraphError> {
    let view = ws.resolver(None).resolve_entity(id, &store.records_about(id)?, &Default::default());
    Ok(called(&view))
}

async fn proposals(State(app): Shared) -> Response {
    answer(app, |app| {
        let pending = app.graph().pending_proposals()?;
        app.graph().read(|ws, store| {
            let label = |id: &str| label(ws, store, id);
            let mut out = Vec::new();
            for p in pending {
                let text = match p.request.object.entity() {
                    Some(target) => label(target)?,
                    None => compact::object(&p.request.object),
                };
                out.push(json!({
                    "digest": p.digest, "subject": p.request.subject, "label": label(&p.request.subject)?, "predicate": label(&p.request.predicate)?,
                    "instructions": instruction_like(&text) || instruction_like(&p.request.rationale),
                    "text": text, "why": p.request.rationale, "now": p.current, "warnings": p.warnings, "code": p.code, "entity": p.request.object.entity(), "link": p.link,
                }));
            }
            Ok(json!(out))
        })
    })
    .await
}

#[derive(Deserialize)]
struct Decision {
    digest: String,
    accept: bool,
    /// The value the person corrected it to.
    #[serde(default)]
    value: Option<String>,
    /// For a link: what the person said it is, and the terms they were shown
    /// that would then mean the same.
    #[serde(default)]
    link: Option<LinkKind>,
    #[serde(default)]
    seen: Option<Vec<String>>,
}

async fn decide(State(app): Shared, Json(decision): Json<Decision>) -> Response {
    answer(app, move |app| {
        if decision.accept {
            let decided = Acceptance { value: decision.value.as_deref(), link: decision.link, seen: decision.seen.as_deref() };
            app.graph().accept_as(&decision.digest, &app.by, &decided)?;
        } else {
            app.graph().reject_proposal(&decision.digest)?;
        }
        Ok(json!({}))
    })
    .await
}

/// Every link between terms of different glossaries.
async fn links(State(app): Shared) -> Response {
    answer(app, |app| Ok(json!(app.graph().links()?))).await
}

async fn suggest_links(State(app): Shared) -> Response {
    answer(app, |app| Ok(json!(app.graph().suggest_links()?))).await
}

/// The recorded facts whose code changed since a person confirmed them.
async fn cited(State(app): Shared) -> Response {
    answer(app, |app| {
        let again: Vec<_> = app.graph().cited()?.into_iter().filter(|c| c.needs_a_look()).collect();
        app.graph().read(|ws, store| {
            let mut out = Vec::new();
            for c in again {
                let text = match c.object.entity() {
                    Some(target) => label(ws, store, target)?,
                    None => compact::object(&c.object),
                };
                out.push(json!({
                    "id": c.id, "subject": c.subject, "label": label(ws, store, &c.subject)?, "predicate": label(ws, store, &c.predicate)?,
                    "text": text, "code": c.code,
                }));
            }
            Ok(json!(out))
        })
    })
    .await
}

#[derive(Deserialize)]
struct Confirmed {
    id: String,
    #[serde(default)]
    lines: Option<String>,
}

async fn confirm(State(app): Shared, Json(confirmed): Json<Confirmed>) -> Response {
    answer(app, move |app| {
        app.graph().confirm_cited(&confirmed.id, &app.by, confirmed.lines.as_deref())?;
        Ok(json!({}))
    })
    .await
}

async fn sync(State(app): Shared) -> Response {
    answer(app, |app| {
        let linked = app.graph().links()?;
        let mut reports = json!(app.graph().sync(&SyncOptions::default())?);
        let lost = links::lost(&linked, &app.graph().links()?, app.graph().workspace());
        if let (Some(reports), false) = (reports.as_array_mut(), lost.is_empty()) {
            reports.push(json!({ "source_id": "links", "outcome": "lost", "lost": lost }));
        }
        let problems = app.graph().gather_feedback()?;
        if let (Some(reports), false) = (reports.as_array_mut(), problems.is_empty()) {
            reports.push(json!({ "source_id": "feedback from other teams", "outcome": "failed", "error": problems.join(" ") }));
        }
        Ok(reports)
    })
    .await
}

/// What this team can share, and what the others have.
async fn teams(State(app): Shared) -> Response {
    answer(app, |app| {
        let graph = app.graph();
        let (team, own) = graph.read(|ws, store| {
            let sources = store.sources()?.into_iter().filter(|s| !sharing::is_borrowed(&s.source_id));
            let own: Vec<_> =
                sources.map(|s| json!({ "id": s.source_id, "facts": s.record_count, "refused": sharing::own_access(ws, &s.source_id) })).collect();
            Ok((sharing::Team::of(ws).map_err(|e| e.to_string()), own))
        })?;
        // Without a shared folder there is nothing to list, but something to say.
        let (offers, problem) = match graph.offers() {
            Ok(offers) => (offers, None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        let offers: Vec<_> =
            offers.iter().map(|o| json!({ "id": o.id, "file": o.header, "problem": o.problem, "borrowed": o.borrowed, "here": ui::state(o) })).collect();
        Ok(json!({ "team": team.as_ref().ok(), "problem": team.as_ref().err().cloned().or(problem), "own": own, "offers": offers, "impact": graph.impact(true).ok(), "waiting": graph.waiting_feedback()?, "counting": graph.workspace().config.team.usage }))
    })
    .await
}

/// Which facts to share or borrow. Without `agreed`, only what they are.
#[derive(Deserialize)]
struct Sharing {
    id: String,
    /// Which facts the person was shown and agreed to.
    #[serde(default)]
    agreed: Option<String>,
}

impl Sharing {
    /// Whether to go ahead: not when the facts are others than were shown.
    fn agreed_to(&self, sha256: &str) -> Result<bool, GraphError> {
        match &self.agreed {
            Some(agreed) if agreed != sha256 => Err(GraphError::InvalidRequest("The facts changed since you looked. Look again.".into())),
            agreed => Ok(agreed.is_some()),
        }
    }
}

async fn publish(State(app): Shared, Json(sharing): Json<Sharing>) -> Response {
    answer(app, move |app| {
        let plan = app.graph().plan_publication(&sharing.id, None, false)?;
        if sharing.agreed_to(&plan.sha256)? {
            app.graph().publish(&plan)?;
        }
        Ok(json!(plan))
    })
    .await
}

async fn borrow(State(app): Shared, Json(sharing): Json<Sharing>) -> Response {
    answer(app, move |app| {
        // Held to the end, so that two requests do not each write the settings.
        let mut graph = app.graph.write().unwrap_or_else(|poisoned| poisoned.into_inner());
        let loan = graph.look_at_loan(&sharing.id)?;
        if sharing.agreed_to(&loan.sha256)? {
            *graph = Arc::new(share::start(&graph, &loan).map_err(|e| GraphError::Config(format!("{e:#}")))?);
        }
        Ok(json!(loan))
    })
    .await
}

/// A fact by its name among the teams, and what a person says of it.
#[derive(Deserialize)]
struct Judged {
    #[serde(flatten)]
    fact: feedback::Fact,
    verdict: feedback::Verdict,
}

async fn judge(State(app): Shared, Json(judged): Json<Judged>) -> Response {
    answer(app, move |app| Ok(json!(app.graph().judge(&judged.fact, &judged.verdict)?))).await
}

#[derive(Deserialize)]
struct Rated {
    #[serde(flatten)]
    fact: feedback::Fact,
    helped: bool,
}

async fn rate(State(app): Shared, Json(rated): Json<Rated>) -> Response {
    answer(app, move |app| {
        app.graph().rate(&[rated.fact], feedback::By::Person, rated.helped)?;
        Ok(json!({}))
    })
    .await
}

#[derive(Deserialize)]
struct Agreed {
    agreed: String,
}

async fn send(State(app): Shared, Json(shown): Json<Agreed>) -> Response {
    answer(app, move |app| {
        app.graph().send_feedback(&shown.agreed)?;
        Ok(json!({}))
    })
    .await
}

#[cfg(test)]
mod tests;
