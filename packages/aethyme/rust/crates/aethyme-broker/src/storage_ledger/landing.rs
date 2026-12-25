//! Whether recorded commits are in their repository's default branch: the
//! proof the storage worker needs before it may remove a recovery archive.
//!
//! The worker asked this of every archive on every pass, one
//! `git merge-base --is-ancestor` per recorded commit, spawned with a plain
//! `git` that inherited the worker's throttled disk priority and had no
//! deadline. On the busiest repository the last pass spent 125 s of its
//! 211 s in eviction, removed nothing, and re-proved the same 1,978 archives
//! unlanded; one probe was seen running for over 50 s.
//!
//! A [`LandingProver`] answers the same question cheaper, and never in the
//! unsafe direction:
//! - each repository's default tip is resolved once per [`TIP_TTL`], not
//!   once per archive; every "contained" answer is then confirmed against
//!   a freshly read tip, so a rewound default branch never lends an old
//!   answer to a removal;
//! - a commit is probed once per tip: "contained" and "not contained" are
//!   facts about two commit ids, so they are kept, and every commit of an
//!   archive is checked against them before any probe;
//! - when the tip moves forward, one `rev-list <new> ^<old>` says which
//!   commits known not contained have since landed; when it moves anywhere
//!   else, everything known is dropped;
//! - only "not contained" is persisted across processes
//!   ([`LandingProver::save`]), and only for commits this process asked
//!   about, so a damaged or stale cache file can keep an archive, never
//!   remove one;
//! - every Git read (tips, ranges and probes) runs at an ordinary disk
//!   priority (`crate::git::prepare_git_child_io`), ignores replace refs,
//!   grafts and lazy fetches, and is bounded by [`PROBE_BUDGET`], by an
//!   active Git deadline, and by [`PROCESS_PROBE_BUDGET`] for all reads of
//!   the process together; an archive whose commits could not be proven
//!   either way is reported unproven and kept.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

mod git_reads;
mod persistence;
mod proof_checks;
mod prover;
mod refusal;
mod shared_prover;
mod tip_reads;

use git_reads::{is_full_commit_id, not_in, read_git, short};
pub use prover::LandingProver;
use prover::{CacheFile, CachedRepository, Read, RepositoryFacts};
pub use refusal::{LandingStats, Refusal};
pub use shared_prover::shared;

/// The cache of facts known not contained, in the host state directory.
pub const CACHE_FILE: &str = "storage-landing-cache.json";

const CACHE_SCHEMA: u32 = 1;

/// How long a resolved default tip is reused before it is read again.
pub const TIP_TTL: Duration = Duration::from_secs(30);

/// One Git read, at most.
pub const PROBE_BUDGET: Duration = Duration::from_secs(20);

/// All Git reads of one process together, at most: the rest stay unproven.
pub const PROCESS_PROBE_BUDGET: Duration = Duration::from_secs(120);

/// A forward move listing more commits than this drops what is known.
const MAX_ADVANCE_COMMITS: usize = 50_000;

/// Facts kept per repository; above it a repository starts over.
const MAX_FACTS_PER_REPOSITORY: usize = 100_000;
