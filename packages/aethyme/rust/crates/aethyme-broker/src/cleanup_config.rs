//! Where the detached background worker reads `[cleanup]` from.
//!
//! Every `[cleanup]` reader used to read the primary checkout's working copy
//! of `.aethyme/config.toml`. A primary checkout can be held far behind its
//! default branch (its sync is refused while a live session or a local change
//! holds it), and then a `[cleanup]` setting merged on the default branch
//! never takes effect: on the busiest repository a `venv_markers` entry
//! merged hours earlier was not in effect because the primary checkout was
//! about 5,000 commits behind.
//!
//! A worker run now resolves the source once, before anything reads
//! `[cleanup]`, and installs it process-wide (worker threads see it too,
//! unlike the thread-local Git deadline and isolation scopes). It reads the
//! default branch `refs/remotes/origin/HEAD` names, as last fetched (never
//! fetching, and never the checked-out branch's upstream, which could be an
//! unmerged branch), only when all of these hold:
//!
//! - the primary checkout's config files equal the blobs at its own `HEAD`
//!   once Git's filters are applied (no local owner edit);
//! - the default branch holds a different config blob;
//! - `HEAD` is an ancestor of the default branch (the checkout is behind,
//!   not diverged);
//! - the default-branch config parses, and its `[cleanup]` table validates.
//!
//! Anything else (a local edit, divergence, no fetched default branch, a Git
//! error or timeout, an unreadable or invalid blob) keeps the working copy,
//! as before. The lookup never fails cleanup. Outside a worker run (every
//! foreground command) readers keep reading the working copy. A working-copy
//! config that changes during the run (size and mtime, then content) sends
//! the rest of the run back to the working copy
//! (`cleanup_config_source_working_copy_changed_during_run`).
//!
//! Each run counts its source and reason in the command's phase metrics
//! (`cleanup_config_source_default_branch`,
//! `cleanup_config_source_working_copy_<reason>`), times the lookup
//! (`cleanup_config_resolve`), and records the result for `broker status`,
//! which shows advice `cleanup.config-source` whenever the two copies differ:
//! that the working copy was kept and why, or that the worker follows the
//! default branch while foreground commands still show the working copy.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

mod advice;
mod file_checks;
mod resolution;
mod resolve;
mod run_readers;
mod run_scope;
mod run_state;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use advice::ADVICE_ID;
#[cfg(test)]
pub(crate) use advice::SUMMARY_KEY;
pub(crate) use advice::record_active;
pub(crate) use advice::status_advice;
use file_checks::stamp;
use file_checks::validate_cleanup_table;
pub(crate) use resolution::CleanupConfigResolution;
pub(crate) use resolution::CleanupConfigSource;
pub(crate) use resolution::FileStamp;
use resolve::git_reason;
pub(crate) use resolve::resolve;
pub(crate) use run_readers::cleanup_config_toml;
pub(crate) use run_readers::tip_venv_markers_once;
pub(crate) use run_scope::RunScope;
pub(crate) use run_scope::installed_for;
pub(crate) use run_state::RunState;
