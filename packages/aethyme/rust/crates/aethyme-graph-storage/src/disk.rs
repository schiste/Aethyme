//! Disk I/O for fragments and index shards.
//!
//! Wraps the pure byte functions in `binary` and `index_shard` with
//! filesystem operations: layout-derived paths, directory creation,
//! atomic writes (write to a sibling tempfile, then rename).
//!
//! Atomic write semantics matter because graph fragments live in
//! git: a partially-written `.bin` file from a crashed indexer
//! must not be staged. Writing to `<path>.tmp` then renaming to
//! `<path>` is the POSIX-portable way to make the file appear
//! atomically — git sees either the old version or the new
//! version, never half-written bytes.

mod atomic;
mod fragments;
mod overlays;
mod shards;

pub(crate) use atomic::{WriteGuard, atomic_write, atomic_write_if};
pub use fragments::{FragmentReadError, FragmentWriteError, read_fragment, write_fragment};
pub use overlays::{OverlayReadError, OverlayWriteError, read_overlay, write_overlay};
pub use shards::{IndexShardReadError, IndexShardWriteError, read_index_shard, write_index_shard};
