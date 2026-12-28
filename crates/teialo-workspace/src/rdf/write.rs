//! The glossary as SKOS, and the catalog as DCAT, in Turtle.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use serde_json::Value;
use teialo_core::{Authority, ConflictStatus, EntityView, Object, vocab};
use teialo_store::Store;

use super::{ABOUT, DCAT, FOAF_NAME, IN_CATALOG, LeftOut, Nested, RDF, SKOS, TITLE, VCARD_NAME, Words, XSD, choose, is_iri, nested, short};
use crate::compact;
use crate::dcat::DcatReport;
use crate::export::{self, ExportRequest, Mappings, STANDARDS};
use crate::skos::SkosReport;
use crate::workspace::{Result, Workspace};

/// Which standard's things an export is of.
#[derive(Clone, Copy, PartialEq)]
enum Of {
    Skos,
    Dcat,
}

impl Of {
    fn space(self) -> &'static str {
        match self {
            Of::Skos => SKOS,
            Of::Dcat => DCAT,
        }
    }
}

/// Write the terms and glossaries of `store` as they are answered now, and the
/// things from other glossaries' files that they lead to.
pub(crate) fn skos(workspace: &Workspace, store: &dyn Store, request: &ExportRequest, out: &mut dyn Write) -> Result<SkosReport> {
    let written = turtle(workspace, store, request, Of::Skos, out)?;
    let Lost { facts, own_words, conflicts, plainer, not_now, proposals, .. } = written.lost;
    let of = |class: &str| written.classes.get(class).copied().unwrap_or_default();
    let (terms, glossaries) = (of("skos:Concept"), of("skos:ConceptScheme"));
    Ok(SkosReport { terms, glossaries, facts, own_words, conflicts, plainer, not_now, proposals, withheld: 0 })
}

/// Write the catalogs and datasets of `store` as they are answered now, the
/// terms they name, and which source said what and when.
pub(crate) fn dcat(workspace: &Workspace, store: &dyn Store, request: &ExportRequest, out: &mut dyn Write) -> Result<DcatReport> {
    let written = turtle(workspace, store, request, Of::Dcat, out)?;
    let Lost { facts, own_words, not_described, conflicts, plainer, not_now, proposals } = written.lost;
    let of = |class: &str| written.classes.get(class).copied().unwrap_or_default();
    let (catalogs, datasets, services, other_terms) = (of("dcat:Catalog"), of("dcat:Dataset"), of("dcat:DataService"), written.other_terms);
    Ok(DcatReport { catalogs, datasets, services, facts, own_words, not_described, other_terms, conflicts, plainer, not_now, proposals, withheld: 0 })
}

#[derive(Default)]
struct Written {
    lost: Lost,
    /// How many things have each standard type.
    classes: BTreeMap<String, usize>,
    other_terms: usize,
}

#[derive(Default)]
struct Lost {
    facts: usize,
    own_words: BTreeMap<String, usize>,
    not_described: BTreeMap<String, usize>,
    conflicts: Vec<LeftOut>,
    plainer: usize,
    not_now: usize,
    proposals: usize,
}

fn turtle(workspace: &Workspace, store: &dyn Store, request: &ExportRequest, of: Of, out: &mut dyn Write) -> Result<Written> {
    let base = export::base(workspace, request)?;
    let sources: BTreeMap<String, String> = export::sources(store, request)?.into_iter().map(|s| (s.source_id, s.synced_at)).collect();
    let now = workspace.now();
    let (schema, resolver, mappings) = (workspace.schema(store)?, workspace.resolver(Some(now.clone())), Mappings::load(workspace, store)?);
    let mut writer = Writer { words: Words::new(base, &mappings), mappings, broader_types: broader_types(store, &now)?, wanted: None };

    let mut written = Written::default();
    let mut views: BTreeMap<String, EntityView> = BTreeMap::new();
    for id in store.subjects()? {
        let mut records = store.records_about(&id)?;
        records.retain(|r| sources.contains_key(&r.provenance.source_id));
        views.insert(id.clone(), resolver.resolve_entity(&id, &records, &schema));
    }
    let types: BTreeMap<&str, BTreeSet<String>> = views.iter().map(|(id, view)| (id.as_str(), writer.standard_types(view))).collect();
    let is = |id: &str, space: &str| types.get(id).is_some_and(|types| types.iter().any(|t| t.starts_with(space)));

    // The standard's own things, then what they lead to outside this
    // workspace's own. A catalog also names the terms it uses.
    let seeds: BTreeSet<&str> = types.keys().copied().filter(|id| is(id, of.space())).collect();
    for id in &seeds {
        let mut classes: BTreeSet<String> = types[id].iter().map(|class| short(class)).collect();
        if classes.contains("dcat:DatasetSeries") {
            // DCAT has a series as a kind of dataset.
            classes.insert("dcat:Dataset".into());
        }
        for class in classes {
            *written.classes.entry(class).or_default() += 1;
        }
    }
    let mut wanted: BTreeSet<String> = BTreeSet::new();
    let mut next: Vec<&str> = seeds.iter().copied().collect();
    while let Some(id) = next.pop() {
        // A term of the team's own is named, and leads no further.
        if wanted.insert(id.to_string()) && (seeds.contains(id) || export::is_address(id)) {
            let links = views[id].properties.iter().flat_map(|p| &p.values).filter_map(|v| v.object.entity());
            let follows = |to: &&str| export::is_address(to) || (of == Of::Dcat && is(to, SKOS));
            next.extend(links.filter(follows).filter_map(|to| views.get_key_value(to)).map(|(to, _)| to.as_str()));
        }
    }
    let nodes: Vec<&EntityView> = wanted.iter().map(|id| &views[id]).collect();
    if of == Of::Dcat {
        written.other_terms = types.iter().filter(|(id, types)| types.contains(&format!("{SKOS}Concept")) && !wanted.contains(**id)).count();
        writer.wanted = Some(wanted.clone());
    }

    for (prefix, iri) in STANDARDS {
        writeln!(out, "@prefix {prefix}: <{iri}> .")?;
    }
    writeln!(out, "@prefix xsd: <{XSD}> .")?;

    let mut file = File::default();
    for view in nodes {
        let id = view.id.as_str();
        for record in store.records_about(id)?.iter().filter(|r| sources.contains_key(&r.provenance.source_id)) {
            if record.provenance.authority == Authority::Proposed {
                written.lost.proposals += 1;
            } else if !record.claim.valid.holds_at(&now) {
                written.lost.not_now += 1;
            } else if of == Of::Dcat && seeds.contains(id) {
                file.said_by.entry(id.to_string()).or_default().insert(record.provenance.source_id.clone());
            }
        }
        writer.node(view, &types, &mut written.lost, &mut file);
    }
    if of == Of::Dcat && !seeds.is_empty() {
        let whole = writer.whole(workspace, &seeds, &types, &sources, &mut file);
        writeln!(out, "\n{}\n    {} .", writer.added("catalog"), whole.lines().join(" ;\n    "))?;
    }
    for (name, node) in &file.nodes {
        let lines = node.lines();
        if !lines.is_empty() {
            writeln!(out, "\n{name}\n    {} .", lines.join(" ;\n    "))?;
        }
    }
    Ok(written)
}

/// Type → the types it is directly a kind of at `now`.
fn broader_types(store: &dyn Store, now: &str) -> Result<BTreeMap<String, Vec<String>>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for record in store.records_with_predicate(vocab::SUBTYPE_OF)? {
        let holds = record.provenance.authority != Authority::Proposed && record.claim.valid.holds_at(now);
        if let (Some(broader), true) = (record.claim.object.entity(), holds) {
            out.entry(record.claim.subject.clone()).or_default().push(broader.to_string());
        }
    }
    Ok(out)
}

/// What is to be written, by the name of each thing.
#[derive(Default)]
struct File {
    nodes: BTreeMap<String, Node>,
    /// Which sources describe each catalog and dataset.
    said_by: BTreeMap<String, BTreeSet<String>>,
}

impl File {
    fn node(&mut self, name: String) -> &mut Node {
        self.nodes.entry(name).or_default()
    }
}

/// Property → values, as Turtle writes them.
#[derive(Default)]
struct Node(Vec<(String, Vec<String>)>);

impl Node {
    /// Whether it was not there yet.
    fn add(&mut self, property: String, value: String) -> bool {
        match self.0.iter_mut().find(|(known, _)| *known == property) {
            Some((_, values)) if values.contains(&value) => return false,
            Some((_, values)) => values.push(value),
            None => self.0.push((property, vec![value])),
        }
        true
    }

    fn take(&mut self, other: Node) {
        for (property, values) in other.0 {
            for value in values {
                self.add(property.clone(), value);
            }
        }
    }

    /// Names and meaning first, for people who read the file.
    fn lines(&self) -> Vec<String> {
        const FIRST: [&str; 10] = [
            "a",
            "skos:prefLabel",
            "dcterms:title",
            "rdfs:label",
            "foaf:name",
            "vcard:fn",
            "skos:altLabel",
            "skos:hiddenLabel",
            "skos:definition",
            "dcterms:description",
        ];
        let mut lines: Vec<&(String, Vec<String>)> = self.0.iter().collect();
        lines.sort_by_key(|(name, _)| FIRST.iter().position(|f| f == name).unwrap_or(FIRST.len()));
        lines.into_iter().map(|(name, values)| format!("{name} {}", values.join(", "))).collect()
    }
}

struct Writer {
    words: Words,
    mappings: Mappings,
    broader_types: BTreeMap<String, Vec<String>>,
    /// The things in the file, if links in the team's own words to others are
    /// left out.
    wanted: Option<BTreeSet<String>>,
}

impl Writer {
    fn name(&self, id: &str) -> String {
        format!("<{}>", export::iri(&self.words.base, id))
    }

    /// The name of something an export adds of its own. No id has it, as an
    /// id's `/` is encoded.
    fn added(&self, path: &str) -> String {
        format!("<{}export/{path}>", self.words.base)
    }

    /// The standard's address for a type or predicate, if a pack gives one.
    fn standard(&self, id: &str) -> Option<String> {
        self.mappings.terms.get(id).map(|term| export::expand(term))
    }

    /// Addresses of the standard types an entity has, by its types and what
    /// those are kinds of.
    fn standard_types(&self, view: &EntityView) -> BTreeSet<String> {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut next = view.entities(vocab::TYPE);
        while let Some(id) = next.pop() {
            if seen.insert(id) {
                next.extend(self.broader_types.get(id).into_iter().flatten().map(String::as_str));
            }
        }
        seen.into_iter().filter_map(|id| self.standard(id).or_else(|| is_standard(id).then(|| id.to_string()))).collect()
    }

    /// Where the thing's name and meaning go: DCAT and FOAF have properties of
    /// their own. One that is there already as itself is not said twice.
    fn naming(view: &EntityView, types: &BTreeSet<String>) -> (&'static str, String) {
        let is = |space: &str| {
            types.iter().chain(view.entities(vocab::TYPE).into_iter().map(str::to_string).collect::<Vec<_>>().iter()).any(|t| t.starts_with(space))
        };
        let (name, about) = if is(SKOS) {
            ("", "")
        } else if is(DCAT) {
            (TITLE, ABOUT)
        } else if is("http://xmlns.com/foaf/") {
            (FOAF_NAME, "")
        } else if is("http://www.w3.org/2006/vcard/") {
            (VCARD_NAME, "")
        } else {
            ("", "")
        };
        let free = |property: &'static str| !property.is_empty() && view.property(property).is_none();
        let definition = if free(about) { about.to_string() } else { format!("{SKOS}definition") };
        (if free(name) { name } else { "" }, definition)
    }

    fn node(&self, view: &EntityView, types: &BTreeMap<&str, BTreeSet<String>>, lost: &mut Lost, file: &mut File) {
        let me = self.name(&view.id);
        let mine = &types[view.id.as_str()];
        // Taken out so that other nodes can be written meanwhile.
        let mut node = file.nodes.remove(&me).unwrap_or_default();
        for class in mine {
            node.add("a".into(), term(class));
        }
        for id in view.entities(vocab::TYPE) {
            // A type that is not a standard's own says more than the standard does,
            // and so does one that the standard's would not be read back as.
            let same = self.standard(id).map_or(is_standard(id), |iri| choose(&self.words.types, &iri) == Some(id));
            if !same {
                node.add("a".into(), self.name(id));
            }
        }
        lost.facts += node.0.iter().map(|(_, values)| values.len()).sum::<usize>();

        let label = view.text(vocab::LABEL);
        let (title, about) = Self::naming(view, mine);
        for property in &view.properties {
            let mut values = property.values.clone();
            if let Some(conflict) = &property.conflict {
                // A thing needs a name to be found by; for the rest, saying
                // neither is better than choosing for the team.
                if conflict.status == ConflictStatus::Unresolved && property.predicate == vocab::LABEL {
                    values.extend(conflict.candidates.first().cloned());
                }
                lost.conflicts.push(LeftOut {
                    id: view.id.clone(),
                    predicate: property.predicate.clone(),
                    written: values.first().map(|v| compact::object(&v.object)),
                    left_out: conflict.candidates.iter().filter(|c| !values.contains(c)).map(|c| compact::object(&c.object)).collect(),
                });
            }
            for value in values {
                let is_text = value.object.as_text().is_some();
                let predicate = property.predicate.as_str();
                let standard = match predicate {
                    vocab::TYPE => continue,
                    // In SKOS a name is preferred or alternative, never both.
                    vocab::ALIAS | vocab::HIDDEN_ALIAS if value.object.as_text() == label => continue,
                    vocab::LABEL if is_text => Some(if title.is_empty() { format!("{SKOS}prefLabel") } else { title.into() }),
                    vocab::ALIAS if is_text => Some(format!("{SKOS}altLabel")),
                    vocab::HIDDEN_ALIAS if is_text => Some(format!("{SKOS}hiddenLabel")),
                    vocab::DEFINITION if is_text => Some(about.clone()),
                    _ => self.standard(predicate).filter(|iri| {
                        let text = value.object.entity().is_none();
                        // A term for a link says nothing true of a text, nor the other way.
                        self.mappings.literal.contains(predicate) == text || (text && nested(iri).is_some())
                    }),
                };
                let iri = standard.clone().unwrap_or_else(|| export::iri(&self.words.base, predicate));

                // On a thing of its own in the standard: an address on a distribution.
                if let (Object::Literal(Value::String(text)), Some(nested)) = (&value.object, nested(&iri))
                    && (!nested.address || is_iri(text))
                {
                    let (qualifiers, plainer) = self.nested(nested, text, &value.qualifiers, &mut node, file);
                    lost.plainer += usize::from(plainer || !value.valid.is_open());
                    lost.facts += 1 + qualifiers;
                    continue;
                }
                let own = !is_standard(&iri) && !export::is_address(predicate);
                if let (true, Some(wanted), Some(to)) = (own, &self.wanted, value.object.entity())
                    && !wanted.contains(to)
                {
                    *lost.not_described.entry(predicate.to_string()).or_default() += 1;
                    continue;
                }
                lost.plainer += usize::from(!value.qualifiers.is_empty() || !value.valid.is_open());
                let object = match &value.object {
                    Object::Entity(id) => self.name(id),
                    Object::Literal(value) => literal(&short(&iri), value),
                };
                // DCAT has a catalog list what is in it, never only the reverse.
                if let (IN_CATALOG, Some(catalog)) = (iri.as_str(), value.object.entity()) {
                    lost.facts += usize::from(file.node(self.name(catalog)).add(member(mine).into(), me.clone()));
                    continue;
                }
                if own {
                    *lost.own_words.entry(predicate.to_string()).or_default() += 1;
                }
                // The team's own word too, where the standard's would not be read back as it.
                if standard.is_some() && self.mappings.terms.contains_key(predicate) && value.object.entity().is_some() {
                    let back = choose(&self.words.links, &iri);
                    if back.is_none() {
                        node.add(self.name(predicate), object.clone());
                    }
                }
                lost.facts += usize::from(node.add(term(&iri), object));
            }
        }
        // What was said of it meanwhile, by a catalog that lists itself.
        node.take(file.nodes.remove(&me).unwrap_or_default());
        file.nodes.insert(me, node);
    }

    /// `[ a dcat:Distribution ; dcat:accessURL <…> ]`, or a thing with a name if
    /// it came in with one. Returns how many qualifiers it took, and whether any
    /// have no place in it.
    fn nested(&self, nested: &Nested, text: &str, qualifiers: &BTreeMap<String, Value>, node: &mut Node, file: &mut File) -> (usize, bool) {
        let value = |name: &str, text: &str| if nested.address { format!("<{text}>") } else { literal(name, &text.into()) };
        let mut inner = Node::default();
        let (mut taken, mut plainer) = (0, false);
        let known = |key: &str, given: &Value| match key {
            "type" => given.as_str().is_some_and(|class| export::check_term(class).is_ok()),
            _ => export::check_term(key).is_ok(),
        };
        if !qualifiers.contains_key("type") {
            inner.add("a".into(), nested.class.into());
        }
        inner.add(nested.values[0].into(), value(nested.values[0], text));
        for (key, given) in qualifiers.iter().filter(|(key, _)| *key != "id") {
            let several = if let Value::Array(several) = given { several.iter().collect() } else { vec![given] };
            if !several.iter().all(|one| known(key, one)) {
                plainer = true;
                continue;
            }
            taken += 1;
            for one in several {
                let object = match one {
                    Value::String(iri) if key == "type" => term(&export::expand(iri)),
                    Value::String(text) if !TEXTS.contains(&key.as_str()) && leads(text) => format!("<{text}>"),
                    other => literal(key, other),
                };
                inner.add(if key == "type" { "a".into() } else { term(&export::expand(key)) }, object);
            }
        }
        match qualifiers.get("id").and_then(Value::as_str).filter(|id| !id.is_empty()) {
            Some(id) => {
                let name = self.name(id);
                file.node(name.clone()).take(inner);
                node.add(nested.property.into(), name);
            }
            None => _ = node.add(nested.property.into(), format!("[ {} ]", inner.lines().join(" ; "))),
        }
        (taken, plainer)
    }

    /// One catalog for the export itself, which lists the others: each stays a
    /// catalog of its own. Its records say which source described what, and
    /// when that was read.
    fn whole(
        &self,
        workspace: &Workspace,
        seeds: &BTreeSet<&str>,
        types: &BTreeMap<&str, BTreeSet<String>>,
        sources: &BTreeMap<String, String>,
        file: &mut File,
    ) -> Node {
        let team = workspace.config.team.name.as_deref();
        let mut whole = Node::default();
        whole.add("a".into(), "dcat:Catalog".into());
        whole.add("dcterms:title".into(), quoted(&team.map_or("Data catalog".into(), |team| format!("{team} data catalog"))));
        whole.add("dcterms:description".into(), quoted("The data catalogs and datasets in this Teialo workspace, each as its sources describe it."));
        if let Some(team) = team {
            whole.add("dcterms:publisher".into(), format!("[ a foaf:Agent ; foaf:name {} ]", quoted(team)));
        }
        let listed: BTreeSet<String> = {
            let lists = |property: &str| ["dcat:catalog", "dcat:dataset", "dcat:service", "dcat:resource", "dcterms:hasPart"].contains(&property);
            let inside = file.nodes.values().flat_map(|node| &node.0).filter(|(property, _)| lists(property)).flat_map(|(_, values)| values.clone());
            // Part of something that is listed: a table of a dataset.
            let parts = file.nodes.iter().filter(|(_, node)| node.0.iter().any(|(p, _)| p == "dcterms:isPartOf" || p == "dcat:inSeries"));
            inside.chain(parts.map(|(name, _)| name.clone())).collect()
        };
        const LISTED: [&str; 4] = ["Catalog", "Dataset", "DatasetSeries", "DataService"];
        for id in seeds.iter().filter(|id| LISTED.iter().any(|class| types[*id].contains(&format!("{DCAT}{class}")))) {
            let name = self.name(id);
            if !listed.contains(&name) {
                whole.add(member(&types[id]).into(), name.clone());
            }
            for source in file.said_by.get(*id).cloned().unwrap_or_default() {
                let record = self.added(&format!("record/{}/{}", export::encode(&source), export::encode(id)));
                let read_at = literal("dcterms:modified", &sources[&source].clone().into());
                let from = format!("<{}source/{}>", self.words.base, export::encode(&source));
                whole.add("dcat:record".into(), record.clone());
                let node = file.node(record);
                node.add("a".into(), "dcat:CatalogRecord".into());
                node.add("foaf:primaryTopic".into(), name.clone());
                node.add("dcterms:modified".into(), read_at.clone());
                node.add("prov:wasDerivedFrom".into(), from.clone());
                let node = file.node(from);
                node.add("a".into(), "prov:Entity".into());
                node.add("rdfs:label".into(), quoted(&source));
                node.add("prov:generatedAtTime".into(), read_at);
            }
        }
        whole
    }
}

/// How a catalog lists a thing with these standard types.
fn member(types: &BTreeSet<String>) -> &'static str {
    let is = |class: &str| types.contains(&format!("{DCAT}{class}"));
    if is("Catalog") {
        "dcat:catalog"
    } else if is("DataService") {
        "dcat:service"
    } else if is("Dataset") || is("DatasetSeries") {
        "dcat:dataset"
    } else {
        "dcat:resource"
    }
}

/// Whether `iri` is a standard's own term.
fn is_standard(iri: &str) -> bool {
    STANDARDS.iter().any(|(_, space)| iri.starts_with(space))
}

/// A standard's address with its prefix where Turtle can read it, or whole.
fn term(iri: &str) -> String {
    let short = short(iri);
    let plain = short.split_once(':').is_some_and(|(_, name)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    });
    if short != iri && plain { short } else { format!("<{iri}>") }
}

/// Properties whose text is never an address, even if it looks like one.
const TEXTS: &[&str] = &["dcterms:title", "dcterms:description", "dcterms:identifier", "rdfs:label", "rdfs:comment", "skos:prefLabel", "foaf:name", "vcard:fn"];

/// Whether a text kept without its kind was an address.
fn leads(text: &str) -> bool {
    export::is_address(text) || (["mailto:", "tel:", "ftp:"].iter().any(|scheme| text.starts_with(scheme)) && is_iri(text))
}

/// `value` as the value of `property`, a term with its prefix. Teialo keeps a date as
/// text, so what a standard's property holds says what type it has.
fn literal(property: &str, value: &Value) -> String {
    let typed = |datatype: &str| format!("{}^^{datatype}", quoted(&value.to_string()));
    match value {
        Value::String(text) => match property {
            "dcterms:issued" | "dcterms:modified" | "dcterms:created" | "dcat:startDate" | "dcat:endDate" => {
                export::date_type(text).map_or_else(|| quoted(text), |datatype| format!("{}^^{datatype}", quoted(text)))
            }
            "dcat:temporalResolution" => format!("{}^^xsd:duration", quoted(text)),
            "dcat:spatialResolutionInMeters" => format!("{}^^xsd:decimal", quoted(text)),
            _ if !TEXTS.contains(&property) && !export::is_address(text) && leads(text) => format!("<{text}>"),
            _ => quoted(text),
        },
        Value::Bool(_) => typed("xsd:boolean"),
        Value::Number(n) if property == "dcat:byteSize" && n.is_u64() => typed("xsd:nonNegativeInteger"),
        Value::Number(n) if n.is_i64() || n.is_u64() => typed("xsd:integer"),
        Value::Number(_) => typed("xsd:double"),
        Value::Null | Value::Array(_) | Value::Object(_) => typed(&format!("<{RDF}JSON>")),
    }
}

fn quoted(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
