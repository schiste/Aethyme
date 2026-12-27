//! Building blocks shared across multiple node kinds.
//!
//! Three types live here:
//!
//! - [`SourceRange`] — `(start_line, end_line)` carried by every node
//!   that has a known location in source. Per schema doc §3, every
//!   kind whose `required` fields include `start_line` / `end_line`
//!   carries a `SourceRange`.
//! - [`Visibility`] — `Public` / `Private` / `Protected` / `Module`,
//!   the canonical four-variant taxonomy used by every kind that has
//!   a visibility modifier (classes, functions, methods, fields,
//!   etc.).
//! - [`ModificationHistory`] — bounded ring buffer of the last three
//!   modifications to a node (commit, timestamp, author). Per schema
//!   doc §7.
//!
//! These types live in their own module rather than alongside any
//! one kind so that 24 different node-kind structs (commits
//! 1.7–1.11) can `use` them without circular dependencies.

mod history;
mod source_range;
mod visibility;

pub use history::{Modification, ModificationHistory};
pub use source_range::{InvalidSourceRange, SourceRange};
pub use visibility::{ALL_VISIBILITIES, UnknownVisibility, Visibility};
