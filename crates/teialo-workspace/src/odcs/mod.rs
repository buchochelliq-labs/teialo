//! Data contracts in the [Open Data Contract Standard](https://bitol-io.github.io/open-data-contract-standard/latest/)
//! (ODCS), version 3, as YAML: tables, columns, keys, owners, and links to
//! the terms they stand for.
//!
//! - `kind = "odcs"` reads a contract, or a folder of them. A contract says
//!   what should be true, not that anyone tested it, so its facts are
//!   `declared`.
//! - [`Graph::export_odcs`](crate::graph::Graph::export_odcs) writes a start on
//!   one from what the graph knows, for a person to finish.
//!
//! What a table, a column or a key is called is for the packs to say: see
//! [`Tables`](crate::behaviours::Tables). `docs/VOCABULARY.md` specifies both ways.

use std::collections::BTreeMap;

use serde::Serialize;

pub use crate::rdf::LeftOut;

pub(crate) mod read;
pub(crate) mod write;

/// The version written, and the newest whose every field is known here.
const VERSION: (u32, u32, u32) = (3, 2, 0);
/// The custom property that ties a table or column to the id it has here.
const ID: &str = "teialoId";
/// How many rows of one table go with one of the other. The standard has no
/// field for it, and its own examples use a custom property of this name.
const CARDINALITY: &str = "cardinality";
/// Links of these types lead to what something means.
const MEANINGS: [&str; 3] = ["businessdefinition", "glossary", "ontology"];

/// What a contract holds, and what it leaves out.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct OdcsReport {
    pub tables: usize,
    pub columns: usize,
    /// Links from tables and columns to the terms they stand for.
    pub terms: usize,
    /// What a person still has to add before it is a contract.
    pub to_finish: Vec<String>,
    /// Facts left out as the standard has no field for them, or because they
    /// lead to what is not in the contract, by predicate.
    pub not_described: BTreeMap<String, usize>,
    /// Disagreements: a contract can give one side only, or neither.
    pub conflicts: Vec<LeftOut>,
    /// Facts left out because they have ended or not begun.
    pub not_now: usize,
    /// Proposals left out, as nobody has accepted them.
    pub proposals: usize,
    /// Facts left out because `onto:scope` limits who may read them.
    pub withheld: usize,
}

impl OdcsReport {
    /// What the contract leaves out and still needs, a sentence each.
    pub fn losses(&self) -> Vec<String> {
        let mut out = crate::export::Lost {
            standard: "ODCS",
            conflicts: &self.conflicts,
            own_words: &BTreeMap::new(),
            plainer: 0,
            not_now: self.not_now,
            proposals: self.proposals,
        }
        .sentences();
        if !self.not_described.is_empty() {
            out.push(format!(
                "left out what a contract has no place for, what not all of its tables share, or what leads to a table that is not in it: {}.",
                crate::export::by_word(&self.not_described)
            ));
        }
        out.push(format!("this is a start, not a contract. Still to add by a person: {}.", self.to_finish.join("; ")));
        out
    }
}

/// A type of a database column: its name as most write it, and its size.
fn column_type(text: &str) -> (String, Option<String>) {
    let text = text.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    let (name, size) = match text.split_once('(') {
        // What is inside `<…>` is part of the type, sizes and all.
        Some((name, rest)) if !name.contains('<') => {
            let (size, after) = rest.split_once(')').unwrap_or((rest, ""));
            (format!("{} {}", name.trim(), after.trim()).trim().to_string(), Some(size.replace(' ', "")))
        }
        _ => (text, None),
    };
    let name = match name.as_str() {
        "int" | "int4" => "integer",
        "int8" | "long" => "bigint",
        "int2" => "smallint",
        "bool" => "boolean",
        "character varying" | "text" | "string" => "varchar",
        "character" => "char",
        "decimal" => "numeric",
        "float8" | "double precision" => "double",
        "float4" => "real",
        "timestamptz" => "timestamp with time zone",
        "timestamp without time zone" => "timestamp",
        _ => return (name, size),
    };
    (name.into(), size)
}

/// Whether two names of a type are the same one. A size that only one gives is
/// no disagreement.
fn same_type(a: &str, b: &str) -> bool {
    let ((a, a_size), (b, b_size)) = (column_type(a), column_type(b));
    a.replace(' ', "") == b.replace(' ', "") && (a_size.is_none() || b_size.is_none() || a_size == b_size)
}

/// The standard's logical type for a type in a database, if it is a common one.
fn logical_type(text: &str) -> Option<&'static str> {
    let (name, _) = column_type(text);
    let first = name.split([' ', '<', '[']).next().unwrap_or_default();
    Some(match first {
        _ if name.ends_with("[]") => "array",
        "varchar" | "char" | "nvarchar" | "nchar" | "varchar2" | "nvarchar2" | "bpchar" | "clob" => "string",
        "integer" | "bigint" | "smallint" | "tinyint" | "mediumint" | "hugeint" | "int64" | "int32" => "integer",
        "numeric" | "number" | "double" | "real" | "float" | "float64" | "bignumeric" | "money" => "number",
        "boolean" => "boolean",
        "date" => "date",
        "timestamp" | "timestamp_ntz" | "timestamp_ltz" | "timestamp_tz" | "datetime" | "datetime2" => "timestamp",
        "time" => "time",
        "array" | "list" => "array",
        "struct" | "record" | "object" | "row" => "object",
        "map" => "map",
        "vector" => "vector",
        _ => return None,
    })
}

/// Whether a column of type `known` can be what a contract calls `logical`.
fn is_logically(logical: &str, known: &str) -> bool {
    let number = |t: &str| t == "integer" || t == "number";
    // Some databases have one type for every number.
    logical_type(known).is_none_or(|known| known == logical || (number(known) && number(logical)))
}

/// The parts of a table's full name, without quotes and in lower case, as
/// databases differ in both.
fn name_parts(name: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut quoted = None;
    for c in name.trim().chars() {
        match (quoted, c) {
            (None, '"' | '`' | '\'') => quoted = Some(c),
            (None, '[') => quoted = Some(']'),
            (Some(end), _) if c == end => quoted = None,
            (None, '.') => parts.push(String::new()),
            _ => parts.last_mut().expect("never empty").extend(c.to_lowercase()),
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_are_compared_by_what_they_are() {
        for (a, b) in [
            ("VARCHAR(36)", "character varying(36)"),
            ("varchar(36)", "VARCHAR"),
            ("DECIMAL(10, 2)", "numeric(10,2)"),
            ("timestamp(6) with time zone", "TIMESTAMPTZ"),
            ("MAP<STRING, INT>", "map<string,int>"),
        ] {
            assert!(same_type(a, b), "{a} {b}");
        }
        for (a, b) in [("int", "bigint"), ("varchar(36)", "varchar(40)"), ("date", "timestamp"), ("MAP<STRING, INT>", "map<string,double>")] {
            assert!(!same_type(a, b), "{a} {b}");
        }
        assert!(is_logically("integer", "NUMBER(38,0)") && is_logically("string", "varchar(2)") && is_logically("string", "uuid"));
        assert!(!is_logically("number", "VARCHAR") && !is_logically("date", "timestamp"));
        assert_eq!((logical_type("ARRAY<INT>"), logical_type("INTEGER[]"), logical_type("json")), (Some("array"), Some("array"), None));
    }

    #[test]
    fn a_name_is_split_outside_its_quotes() {
        assert_eq!(name_parts("\"Shop\".`my.schema`.[Orders]"), ["shop", "my.schema", "orders"]);
    }
}
