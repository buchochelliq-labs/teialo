//! Reserved predicates and types understood by the core.

pub const TYPE: &str = "onto:type";
pub const LABEL: &str = "onto:label";
pub const DEFINITION: &str = "onto:definition";
pub const ALIAS: &str = "onto:alias";
/// A name to find a thing by that is not shown as one of its names, such as a
/// common misspelling.
pub const HIDDEN_ALIAS: &str = "onto:hidden_alias";
pub const SUBTYPE_OF: &str = "onto:subtype_of";
pub const CARDINALITY: &str = "onto:cardinality";
pub const RANGE: &str = "onto:range";
/// Who may read: as a qualifier, the scope of that one claim; as a predicate,
/// the scope of everything about its subject. The value is a name or a list
/// of names, which mean what the host says they mean.
pub const SCOPE: &str = "onto:scope";

/// What a type is for, said by a pack: the section its entities are listed
/// in, and whether they come with every answer or have a lifecycle. The value
/// is an object; `teialo-workspace` reads it.
pub const BEHAVIOUR: &str = "onto:behaviour";
/// On a predicate, `true`: its value is part of an entity's one-line summary.
pub const SUMMARY: &str = "onto:summary";

/// On a type or a predicate: the term of a published vocabulary that it is a
/// case of, such as `skos:broader`. Exports use the term, so other tools can
/// read the facts; answers do not.
pub const MAPS_TO: &str = "onto:maps_to";

pub const PREDICATE_TYPE: &str = "onto:Predicate";
pub const TYPE_TYPE: &str = "onto:Type";

/// Predicates whose literal values are indexed for search.
pub const SEARCHABLE: &[&str] = &[LABEL, DEFINITION, ALIAS, HIDDEN_ALIAS];

/// What `id` is a part of: `model.orders` for the column `model.orders#net`.
/// An address (`https://…`, `urn:…`) names one thing whatever is in it.
pub fn whole(id: &str) -> Option<&str> {
    let address = ["https://", "http://", "urn:"].iter().any(|scheme| id.starts_with(scheme));
    id.split_once('#').filter(|_| !address).map(|(whole, _)| whole)
}
