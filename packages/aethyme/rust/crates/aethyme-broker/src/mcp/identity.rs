//! Content identities: source trees, lockfiles and single files.
//!
//! A source tree inside a Git checkout is identified by the index entries
//! under it (blob ids are content addresses) plus the content of every
//! changed or untracked, not ignored, file; outside Git (or for an ignored
//! directory) by every file's path and content, skipping `.git` and
//! `node_modules`. Both are capped by [`Limits`], so a `source` inside a large
//! outer repository fails fast instead of hashing it.
//!
//! Git identities are cached under `<host state>/mcp/identity-cache/` for
//! [`CACHE_TTL_MS`], keyed by the path, the checkout's HEAD, its index file's
//! size and mtime, and the source directory's mtime, all read without
//! spawning Git. Within the TTL an edit that changes none of those is not
//! seen; the TTL is short for that reason.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

mod cache;
mod digest;
mod git_tree;
mod markers;
mod tree;

pub use cache::tree_identity_cached;
pub use digest::{content_digest, lockfile_digest, walk_tree_identity};
use git_tree::git_tree_identity;
use markers::git_marker;
use tree::too_large;
pub use tree::tree_identity;

/// Caps for hashing a tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_files: usize,
    pub max_bytes: u64,
}

pub const DEFAULT_LIMITS: Limits = Limits {
    max_files: 20_000,
    max_bytes: 256 * 1024 * 1024,
};

pub const CACHE_TTL_MS: u64 = 15_000;
pub const CACHE_DIRECTORY: &str = "identity-cache";

/// Lockfiles whose content is part of a key and of the copy choice.
pub const LOCKFILES: &[&str] = &[
    "pnpm-lock.yaml",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "Cargo.lock",
    "go.sum",
    "uv.lock",
    "poetry.lock",
];

/// Files larger than this are identified by size only.
const LARGE_FILE: u64 = 64 * 1024 * 1024;
