//! An ontology workspace: the `teialo.toml` in a repository, the sources it
//! configures, the local store they sync into, and the proposal review flow.

pub mod add;
pub mod behaviours;
pub mod command;
pub mod compact;
pub mod config;
pub mod dcat;
pub mod digest;
pub mod evidence;
pub mod export;
pub mod feedback;
pub mod git;
pub mod graph;
pub mod issues;
pub mod kinds;
pub mod layouts;
pub mod links;
pub mod local;
pub mod lock;
pub mod meanings;
pub mod odcs;
pub mod pack;
pub mod proposals;
mod rdf;
pub mod sharing;
pub mod skos;
pub mod sssom;
pub mod takeout;
pub mod wiki;
pub mod wikibuild;
pub mod workspace;

pub use config::{Config, SourceConfig};
pub use graph::{Graph, GraphBuilder, GraphError};
pub use kinds::{SourceKind, SourceKinds, SourceRole};
pub use workspace::{HostSource, SyncOptions, SyncOutcome, SyncReport, Workspace, WorkspaceError, now_rfc3339};
