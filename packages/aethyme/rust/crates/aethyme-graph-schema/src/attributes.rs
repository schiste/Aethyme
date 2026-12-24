//! Common attributes that appear on many nodes and edges.
//!
//! Three types live here:
//!
//! - [`Confidence`] — an integer confidence score in milli-units
//!   (0–1000). Appears on every edge (per schema doc §4.6) and on
//!   any node whose value is heuristically derived (`UnresolvedSymbol`,
//!   `Tests` edges, etc.). Integer-only to preserve byte-determinism
//!   in fragment serialization.
//! - [`Source`] — provenance of a fact: parsed structurally, resolved
//!   from code, or computed at index time. Appears on every edge.
//! - [`BindingKind`] — for cross-language edges, the convention used
//!   to bridge the language boundary (PyO3, napi, wasm-bindgen, FFI,
//!   or unknown). Optional attribute on edges marked
//!   `language_boundary: true`.
//!
//! Other per-kind / per-edge-kind attributes live with their owning
//! kind in `nodes/*` (commits 1.6–1.11) or `edges` (commit 1.12).

mod binding_kind;
mod confidence;
mod source;

pub use binding_kind::{ALL_BINDING_KINDS, BindingKind, UnknownBindingKind};
pub use confidence::{Confidence, ConfidenceOutOfRange};
pub use source::{ALL_SOURCES, Source, UnknownSource};
