//! Judging closed checkouts cheaply before the removal proofs run.
//!
//! Selection judges each closed-checkout group with several Git processes and
//! worktree walks. Two kinds of group never need them:
//!
//! - **Decided by the database.** A group one of whose sessions is inside the
//!   closed-worktree grace, or whose checkout an open session still uses, is
//!   kept whatever its files say. [`database_keep`] decides that from the
//!   session rows, the retention policy and the open-session path index the
//!   pass already resolved.
//! - **Remembered.** A group kept for a reason that only a change of its
//!   checkout or of the default branch can lift is kept again while nothing
//!   it depended on changed ([`keep_memo_entry_holds`]). The change signal
//!   is read from files, never by starting Git.
//!
//! Both only ever keep a checkout: a group they do not keep goes through
//! every proof as before, and apply re-proves every selected checkout under
//! its locks.
//!
//! The module also times each check kind of the judgment
//! ([`CheckKind`], [`take_check_timings`]) for the slice record.

use super::{
    AutoCleanupCheckTimings, AutoCleanupCheckoutGroup, AutoKeptCheckout, CheckTiming,
    KEEP_MEMO_MAX_AGE_MS, KeepMemoEntry, LiveOverlapEvidence, ResolvedWorktreePath,
    first_live_worktree_overlap, keep_memo_fingerprint, overlap_resolution_error,
    registration_head,
};
use crate::types::Session;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod changed_paths;
mod check_tally;
mod check_timers;
mod checkout_files;
mod database_keep_verdict;
mod keep_memo_verdict;
mod memo_codes;
mod memo_settle;
mod signal;
#[cfg(test)]
pub(crate) use memo_settle::MEMO_SETTLE_OVERRIDE_MS;

use changed_paths::changed_path_files;
use changed_paths::changed_path_of;
use changed_paths::changed_path_parts;
use changed_paths::modified_since;
pub(crate) use check_tally::CheckKind;
pub(crate) use check_tally::note_check;
pub(crate) use check_tally::take_check_timings;
pub(crate) use check_timers::check_timer;
pub(crate) use check_timers::timed;
use checkout_files::checkout_admin_dirs;
pub(crate) use checkout_files::checkout_head_from_files;
use checkout_files::file_state;
pub(crate) use database_keep_verdict::database_keep;
pub(crate) use keep_memo_verdict::MemoContext;
pub(crate) use keep_memo_verdict::keep_memo_entry_for;
pub(crate) use keep_memo_verdict::keep_memo_entry_holds;
pub(crate) use keep_memo_verdict::remembered_kept;
pub(crate) use memo_codes::MEMO_IGNORED;
pub(crate) use memo_codes::MEMO_NOT_CONTAINED;
pub(crate) use memo_codes::MEMO_UNCOMMITTED;
pub(crate) use memo_codes::MEMO_UNMARKED_DELETIONS;
pub(crate) use memo_codes::memoised_code;
use memo_settle::memo_settle_ms;
pub(crate) use signal::CheckoutSignal;
pub(crate) use signal::checkout_signal;
