//! Rescue then close: the committed work of a session that has been dead for
//! days is pushed to a ref of its own on the remote, and only then does the
//! abandonment window close the session.
//!
//! Owner decision (2026-11-30): "for sessions dead for days with unpushed
//! commits, push their commits to a rescue ref on the remote, then close
//! them." Without it the unpushed class keeps growing on a busy repository,
//! because the work exists nowhere but the local checkout.
//!
//! A session is a candidate when the abandonment lane has already passed
//! every other close check under the per-session operation claim (no live process use, no running
//! operation or gate, not in the merge queue, holder gone or moved on), its
//! work class is `unpushed`, and it has been idle for
//! `[cleanup] rescue_unpushed_after_days` (default 3, `0` is off). Then:
//!
//! - **Uncommitted work is never committed for the agent.** A stash, an
//!   operation in progress, or a staged, unstaged or untracked change leaves
//!   the session on today's path (the recovery archive after the class
//!   window); it is counted as `session_rescue_skipped_uncommitted`.
//! - **Hooks run.** The push never skips the repository's pre-push hook
//!   (`--no-verify` is never used): its secret scan must see rescued commits.
//!   A refusal keeps the session with a back-off
//!   (`session_rescue_failed_hook_refused`) and is never retried without the
//!   hook. Rescue refs are readable by anyone with fetch access to the remote.
//! - **Ambiguity stays small.** The push's journal row carries a scope the
//!   broker derives from the exact command line (`session-rescue:<ref>`,
//!   never declarable). An `outcome_unknown` rescue does not block other
//!   sessions' writes, only its own session's and any write naming the ref;
//!   the next admission settles it from `ls-remote` of that ref.
//! - **The push** sends the session HEAD to
//!   `refs/aethyme/rescue/<session-id>` on `origin` as a coordinated Git
//!   write, a plain create (no force). The ref already at that commit counts
//!   as success; at another commit, the commit goes to
//!   `refs/aethyme/rescue/<session-id>-<first 12 of the commit>`. Nothing is
//!   ever written under `refs/heads/` or `refs/tags/`.
//! - **Verify** with `ls-remote` that the remote ref equals the head before
//!   the session closes.
//! - **A failure keeps the session** (no `origin`, a push that failed or
//!   whose outcome is unknown, a ref that does not read back), records the
//!   reason in meta and backs off one hour, doubling per failure up to a day.
//!   A repository with no remote at all has nothing to rescue to and keeps
//!   today's path.
//!
//! The close that follows is the ordinary abandonment close: its
//! `session.abandoned` event and the automation note name the rescue ref,
//! and the recovery archive is still written when the checkout is retired.
//! Restore with `git fetch origin refs/aethyme/rescue/<id>`.
//!
//! Known limit: rescue refs are never deleted from the remote (a follow-up).

use crate::{Broker, CoordinatedCommand, OperationEffect, OperationProvider, QueueWait, Session};
use std::time::{Duration, Instant};

mod backoff;
mod close_verdict;
mod outcomes;
mod push;
mod ref_names;
mod time_floor;

use outcomes::Failure;
pub(crate) use outcomes::RescueDecision;
pub(crate) use outcomes::RescuedRef;
use ref_names::backoff_key;
use ref_names::rescue_ref_names;
use time_floor::min_time_left;
#[cfg(test)]
pub(crate) use time_floor::set_min_time_left_for_test;

/// Every rescue ref lives under this prefix and nowhere else.
pub(crate) const RESCUE_REF_PREFIX: &str = "refs/aethyme/rescue/";

/// The remote a rescue pushes to.
const RESCUE_REMOTE: &str = "origin";

/// Rescue pushes one retirement or abandonment pass may start.
pub(crate) const MAX_RESCUES_PER_PASS: u32 = 5;

/// The longest one push may wait for the repository write lane and run.
const PUSH_WAIT_MAX_SECS: u64 = 60;

/// Less than this left of the pass deadline: defer to a later pass.
const MIN_TIME_LEFT: Duration = Duration::from_secs(5);

const BACKOFF_BASE_MS: i64 = 60 * 60 * 1000;

const BACKOFF_MAX_MS: i64 = 24 * 60 * 60 * 1000;

const AUTHORIZATION: &str = "repository policy cleanup.rescue_unpushed_after_days \
     (owner approved rescue refs for long-dead sessions, 2026-11-30)";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rescue_names_stay_under_the_rescue_prefix() {
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let (primary, suffixed) = rescue_ref_names(41, commit).unwrap();
        assert_eq!(primary, "refs/aethyme/rescue/41");
        assert_eq!(suffixed, "refs/aethyme/rescue/41-0123456789ab");
        assert!(rescue_ref_names(-1, commit).is_none());
        assert!(rescue_ref_names(1, "../heads/main").is_none());
        assert!(rescue_ref_names(1, "abc").is_none());
    }
}
