//! The stored answers and the watcher, where file watching is supported.

use super::{
    ANSWER_MAX_AGE, ANSWERS, CLAIMS, COALESCE, EPOCH, FLUSH_EVERY, LOCK, Miss, OWN_STREAM_CAP,
    READY, RETRY_FIRST, RETRY_MAX, SEEN, STALE_TEMPORARY, STATUS, STATUS_EVERY, WANTED,
    WANTED_ACTIVE, WANTED_KEEP, WANTED_REFRESH,
};
use crate::environments::supervisor::{SupervisorWork, TickOutcome};
use crate::file_lock::{ExclusiveFileLock, SharedFileLock, open_lock_file};
use notify::{RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime};

mod changes;
mod claim_sweep_removal;
mod claims;
mod core;
mod flushing;
mod hints;
mod index_file;
mod pacing;
mod reading;
mod records;
mod requests;
mod retries;
mod review;
mod run_loop;
mod service;
mod service_hooks;
mod startup;
mod stats;
mod stream_release;
mod streams;
mod temporary_removal;
mod writing;

pub(crate) use claims::claim;
use claims::claim_name;
#[cfg(test)]
pub(crate) use claims::claim_path;
pub(crate) use core::Core;
use hints::hint;
pub(crate) use hints::key_for;
use hints::now_ms;
use index_file::index_stamp;
use pacing::coalesce;
use pacing::write_status;
pub(super) use reading::observe;
pub(super) use reading::read_answer;
use records::Answer;
use records::IndexStamp;
pub(crate) use records::Observed;
use requests::is_commit_id;
use requests::request_watch;
use requests::watcher_is_alive;
pub(crate) use retries::Retries;
pub(crate) use review::review;
use run_loop::Events;
pub(crate) use run_loop::Tagged;
pub(crate) use run_loop::run;
#[cfg(test)]
pub(crate) use run_loop::run_with;
pub use service::WorktreeWatchService;
#[cfg(test)]
pub(crate) use startup::Started;
pub(crate) use startup::start;
use startup::wanted;
pub(crate) use stats::Stats;
pub(crate) use streams::Placement;
pub(crate) use streams::Streams;
use temporary_removal::remove_stale_temporaries;
pub(super) use writing::request_supervisor;
pub(crate) use writing::write_answer;
use writing::write_atomically;
