//! Test kit for Teialo.
//!
//! **For your own tests**, with this crate as the only dev-dependency:
//! [`graph()`] builds a graph in a few lines, in memory and with no files, and
//! [`assert_snapshot!`] keeps what it answers in a file beside your tests.
//! The answers are the same on every run: the graph's clock is fixed.
//!
//! ```
//! use teialo_testkit::{assert_snapshot, graph};
//!
//! let cases = graph()
//!     .is_a("matter:acme-v-globex", "Matter")
//!     .label("matter:acme-v-globex", "Acme v. Globex")
//!     .link("matter:acme-v-globex", "heard_by", "court:chancery")
//!     .build();
//!
//! assert_eq!(cases.label("matter:acme-v-globex").as_deref(), Some("Acme v. Globex"));
//! # if false {
//! assert_snapshot!("acme", cases.show_entity("matter:acme-v-globex"));
//! # }
//! ```
//!
//! **For agent and human interaction** with the MCP server (feature
//! `sessions`), three tiers share one `Session` and `Transcript` format:
//! 1. `scenario`: scripted YAML scenarios, deterministic, every PR.
//! 2. `agent` (feature `llm`): a real model behind an OpenAI-compatible API
//!    (a small local model in CI) with a scripted human, or a second model
//!    playing the person (`human`); assertions are invariants.
//! 3. Recorded transcripts from either tier can be replayed with `replay`.
//!
//! (Not links: those modules exist only with their feature.)

#[cfg(feature = "llm")]
pub mod agent;
#[cfg(feature = "sessions")]
pub mod calibration;
#[cfg(feature = "llm")]
pub mod claude_code;
#[cfg(feature = "sessions")]
pub mod derive;
#[cfg(feature = "llm")]
pub mod eval;
#[cfg(feature = "llm")]
pub mod fake_model;
#[cfg(feature = "sessions")]
pub mod fixture;
#[cfg(feature = "llm")]
pub mod human;
#[cfg(feature = "sessions")]
pub mod invariants;
#[cfg(feature = "sessions")]
pub mod scenario;
#[cfg(feature = "sessions")]
pub mod session;
#[cfg(feature = "llm")]
pub mod stats;
#[cfg(feature = "sessions")]
pub mod transcript;

pub mod graph;
pub mod snapshot;

#[cfg(feature = "sessions")]
pub use fixture::{Backend, Fixture};
pub use graph::{GraphFixture, GraphFixtureBuilder, graph};
#[cfg(feature = "sessions")]
pub use session::Session;
#[cfg(feature = "sessions")]
pub use transcript::{Event, Transcript, replay};

// What a test needs beside the kit, so the kit is its only dependency.
pub use teialo_core::{Authority, Claim, Layer, Object, Source, Validity, vocab};
pub use teialo_workspace::graph::{ContextRequest, EntityRequest, Graph, OverviewRequest, PathRequest, ProposalRequest, SearchRequest};
pub use teialo_workspace::{digest, graph as requests};
