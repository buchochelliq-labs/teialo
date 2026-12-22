//! Teialo as a library, for a program that has it inside: the graph of a
//! team's agreed facts, asked directly, without the `teialo` command or the
//! MCP server.
//!
//! ```toml
//! teialo = { version = "0.1", default-features = false }
//! ```
//!
//! Without default features there is no command-line parsing, terminal
//! drawing, async runtime, MCP or SQLite, and [`Graph::builder`] touches no
//! file, runs no program and opens no connection. The `sqlite` feature adds
//! [`teialo_store::SqliteStore`].
//!
//! ```
//! use teialo::{Authority, Claim, ContextRequest, Graph, Layer, vocab};
//!
//! let graph = Graph::builder()
//!     .claims(
//!         "app",
//!         Layer::Repository,
//!         Authority::Declared,
//!         [
//!             Claim::literal("concept:account", vocab::LABEL, "Account"),
//!             Claim::literal("concept:account", vocab::DEFINITION, "A company we sell to."),
//!         ],
//!     )
//!     .build()?;
//! graph.sync(&Default::default())?;
//! let context = graph.context(ContextRequest { terms: vec!["account".into()], ..Default::default() })?;
//! assert_eq!(context.entities[0].facts, ["definition: A company we sell to. [app declared]"]);
//! # Ok::<(), teialo::GraphError>(())
//! ```
//!
//! [`Graph`] says what each answer carries; `docs/EMBEDDING.md` in the
//! repository is the guide.

pub use teialo_core::{
    Authority, Claim, EntityView, Layer, Object, Page, Provenance, Record, ResolutionMode, Source, SourceError, SourceInfo, Validity, Value, vocab,
};
pub use teialo_store::{MemoryStore, Store, StoreError};
pub use teialo_workspace::digest::{DigestOptions, DigestStyle};
pub use teialo_workspace::graph::*;
pub use teialo_workspace::{SourceRole, SyncOptions, SyncOutcome, SyncReport, Workspace};
pub use {teialo_core, teialo_store, teialo_workspace};
