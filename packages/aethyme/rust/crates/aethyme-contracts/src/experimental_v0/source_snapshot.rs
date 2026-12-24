//! Source snapshot identity (`SourceSnapshotId`).
//!
//! A [`SourceSnapshotId`] names an exact set of source files: their raw path
//! bytes, kind and mode, and raw content bytes. Two snapshots have the same ID
//! if and only if they contain byte-identical files at byte-identical paths
//! with the same modes. It is the identity a contribution's base and result
//! (plan §5.2) and an E1 evidence bundle refer to.
//!
//! ## What it is not
//!
//! - **Not a Git object id.** A Git tree id hashes Git's own object encoding
//!   with SHA-1 (or SHA-256 in SHA-256 repositories). This ID hashes raw bytes
//!   with SHA-256 and does not depend on Git, so a snapshot captured from a
//!   filesystem, an archive or a Worker gets the same ID as the same files
//!   committed to Git.
//! - **Not the graph manifest digest.** `GraphAuthorityManifest`'s
//!   `source_tree_sha256` hashes `git ls-tree` records (Git object ids); see the
//!   L0 audit, slice D. Different preimage, different purpose.
//! - **Not execution identity.** Equal source does not imply equal build inputs
//!   (toolchain, environment, generated files); that is #670's
//!   ExecutionSnapshot.
//!
//! ## Encoding (v0)
//!
//! The ID is `sha256:` followed by the lowercase hex SHA-256 of the manifest:
//!
//! ```text
//! manifest = "aethyme source-snapshot v0" NUL
//!            entry*                          ; sorted by raw path bytes
//! entry    = mode SP content-sha256-hex SP path NUL
//! mode     = "100644" | "100755" | "120000"  ; Git's modes for these kinds
//! ```
//!
//! The record layout mirrors `git ls-tree -z`, so it is easy to inspect and
//! to reproduce with standard tools. The NUL terminator is unambiguous because
//! paths containing NUL are rejected. `content-sha256-hex` is the plain SHA-256
//! of the file's bytes (for a symlink, of its target bytes), so any single
//! entry can be checked with `shasum -a 256`.
//!
//! A one-file snapshot can be checked from a shell. Emit each NUL on its own:
//! in `printf`, a `\0` followed by digits is read as an octal escape, so
//! `'v0\0100644'` silently produces `v0@644`.
//!
//! ```sh
//! c=$(printf 'hello\n' | shasum -a 256 | cut -d' ' -f1)
//! { printf 'aethyme source-snapshot v0'; printf '\000'
//!   printf '100644 %s README.md' "$c"; printf '\000'; } | shasum -a 256
//! # d92b8298c08acf7af553350cfd4fa426c784f4274cf4f28d8cac625da1765378
//! ```
//!
//! No normalization is applied: not to line endings, not to Unicode, not to
//! case. Paths sort by their raw bytes. A path the rules below cannot represent
//! is refused, never rewritten (plan §5.3).
//!
//! Identity is faithful to the tree, not to the host. Paths that differ only by
//! letter case (`README.md`, `readme.md`) or by Unicode composition are
//! distinct, valid entries, as they are in Git. Whether a snapshot can be
//! checked out on a case-insensitive or normalizing filesystem (APFS, NTFS) is
//! decided at materialization, which must refuse such collisions explicitly
//! rather than let the filesystem keep one file and drop the other.

use super::digest;
pub use super::digest::ID_PREFIX;
use data_encoding::HEXLOWER;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

mod entry;
mod entry_fields;
mod entry_kind;
mod manifest;
mod path_rules;
mod snapshot_id;

use path_rules::{check_file_directory_conflicts, validate_path};

/// Domain-separation header that starts every v0 manifest.
pub const MANIFEST_HEADER: &[u8] = b"aethyme source-snapshot v0\0";

/// Longest accepted path, in bytes. Longer paths are refused, not truncated.
pub const MAX_PATH_BYTES: usize = 4096;

/// The kind and mode of one entry. v0 supports exactly the three kinds a
/// plain checkout can materialize without extra machinery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryKind {
    /// A non-executable regular file (Git mode `100644`).
    Regular,
    /// An executable regular file (Git mode `100755`).
    Executable,
    /// A symbolic link; its content is the raw link-target bytes (Git mode
    /// `120000`).
    Symlink,
}

/// One file in a snapshot: raw path bytes, kind, and the SHA-256 of its raw
/// content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceEntry {
    path: Vec<u8>,
    kind: EntryKind,
    content_sha256: [u8; 32],
}

/// A validated set of entries in canonical (raw path byte) order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceSnapshot {
    entries: Vec<SourceEntry>,
}

/// The encoded identity of a [`SourceSnapshot`]: `sha256:<64 lowercase hex>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourceSnapshotId(String);

/// Why a path cannot be part of a v0 snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PathRejection {
    #[error("the path is empty")]
    Empty,
    #[error("the path is longer than {MAX_PATH_BYTES} bytes")]
    TooLong,
    #[error("the path contains a NUL byte")]
    ContainsNul,
    #[error("the path is absolute")]
    Absolute,
    #[error("the path ends with '/'")]
    TrailingSlash,
    #[error("the path has an empty component ('//')")]
    EmptyComponent,
    #[error("the path has a '.' or '..' component")]
    RelativeComponent,
    #[error("the path has a '.git' component")]
    GitComponent,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SourceSnapshotError {
    #[error("invalid source path {}: {reason}", lossy(.path))]
    InvalidPath {
        path: Vec<u8>,
        reason: PathRejection,
    },
    #[error("duplicate source path {}", lossy(.path))]
    DuplicatePath { path: Vec<u8> },
    #[error("{} is both a file and a directory", lossy(.path))]
    FileDirectoryConflict { path: Vec<u8> },
    #[error("unsupported entry mode {mode}: v0 supports only 100644, 100755 and 120000")]
    UnsupportedMode { mode: String },
    #[error("malformed source snapshot id {encoded:?}: expected sha256:<64 lowercase hex>")]
    MalformedId { encoded: String },
}

fn lossy(bytes: &[u8]) -> String {
    format!("{:?}", String::from_utf8_lossy(bytes))
}

#[cfg(test)]
mod tests;
