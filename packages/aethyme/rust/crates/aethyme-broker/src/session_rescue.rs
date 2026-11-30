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

use std::time::{Duration, Instant};

use crate::{Broker, CoordinatedCommand, OperationEffect, OperationProvider, QueueWait, Session};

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

#[cfg(test)]
thread_local! {
    static MIN_TIME_LEFT_FOR_TEST: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}

/// Override the least pass time left that starts a rescue, on this thread
/// (tests only), so the deferral does not depend on a real clock.
#[cfg(test)]
pub(crate) fn set_min_time_left_for_test(left: Option<Duration>) {
    MIN_TIME_LEFT_FOR_TEST.with(|cell| cell.set(left));
}

#[cfg(test)]
fn min_time_left() -> Duration {
    MIN_TIME_LEFT_FOR_TEST.with(|cell| cell.get().unwrap_or(MIN_TIME_LEFT))
}

#[cfg(not(test))]
const fn min_time_left() -> Duration {
    MIN_TIME_LEFT
}

const BACKOFF_BASE_MS: i64 = 60 * 60 * 1000;
const BACKOFF_MAX_MS: i64 = 24 * 60 * 60 * 1000;
const AUTHORIZATION: &str = "repository policy cleanup.rescue_unpushed_after_days \
     (owner approved rescue refs for long-dead sessions, 2026-11-30)";

fn backoff_key(session_id: i64) -> String {
    format!("session_rescue.backoff.{session_id}")
}

/// A rescue ref that holds a session's head on the remote, as read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RescuedRef {
    pub remote: String,
    pub reference: String,
    pub commit: String,
}

/// What the rescue decided for a session about to close.
#[derive(Debug)]
pub(crate) enum RescueDecision {
    /// Not a rescue case: the close goes ahead exactly as without this module.
    NotApplicable,
    /// The head is on the remote under this ref, verified.
    Rescued(RescuedRef),
    /// Keep the session; judge it again at `revisit_at_ms` when given.
    Keep { revisit_at_ms: Option<i64> },
}

/// Why a rescue did not complete. Each is a counter and a meta record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    NoOrigin,
    TargetUnresolved,
    RemoteAsk,
    RefConflict,
    PushFailed,
    HookRefused,
    PushUnknown,
    NotVerified,
}

impl Failure {
    const fn code(self) -> &'static str {
        match self {
            Self::NoOrigin => "no_origin",
            Self::TargetUnresolved => "target_unresolved",
            Self::RemoteAsk => "remote_ask",
            Self::RefConflict => "ref_conflict",
            Self::PushFailed => "push_failed",
            Self::HookRefused => "hook_refused",
            Self::PushUnknown => "push_unknown",
            Self::NotVerified => "not_verified",
        }
    }

    const fn counter(self) -> &'static str {
        match self {
            Self::NoOrigin => "session_rescue_failed_no_origin",
            Self::TargetUnresolved => "session_rescue_failed_target_unresolved",
            Self::RemoteAsk => "session_rescue_failed_remote_ask",
            Self::RefConflict => "session_rescue_failed_ref_conflict",
            Self::PushFailed => "session_rescue_failed_push_failed",
            Self::HookRefused => "session_rescue_failed_hook_refused",
            Self::PushUnknown => "session_rescue_failed_push_unknown",
            Self::NotVerified => "session_rescue_failed_not_verified",
        }
    }
}

/// The ref a session's head is rescued under, or `None` when `session_id`
/// or `commit` could make an unsafe name. Only ever under [`RESCUE_REF_PREFIX`].
fn rescue_ref_names(session_id: i64, commit: &str) -> Option<(String, String)> {
    if session_id < 0 || commit.len() < 12 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let primary = format!("{RESCUE_REF_PREFIX}{session_id}");
    let suffixed = format!("{primary}-{}", &commit[..12]);
    Some((primary, suffixed))
}

impl Broker {
    /// Decide and, for a candidate, perform the rescue of `session` before
    /// the abandonment window closes it. Called under the per-session operation
    /// claim (the lifecycle claim is taken later, for the close), after the
    /// work class read `unpushed` and every other check passed.
    pub(crate) fn rescue_before_close(
        &mut self,
        session: &Session,
        idle_ms: i64,
        rescue_ms: i64,
        process_table: &crate::session_holder::RecordedHolderProcessTable,
        deadline: Option<Instant>,
    ) -> RescueDecision {
        if rescue_ms <= 0 {
            return RescueDecision::NotApplicable;
        }
        if idle_ms < rescue_ms {
            crate::phase_telemetry::add("session_rescue_skipped_young", Duration::ZERO);
            return RescueDecision::NotApplicable;
        }
        // Nothing to rescue to: the unpushed lane has no meaning without a
        // remote, and the close keeps its path.
        if self.repo_handle().remotes().unwrap_or_default().is_empty() {
            crate::phase_telemetry::add("session_rescue_skipped_no_remote", Duration::ZERO);
            return RescueDecision::NotApplicable;
        }
        let commit = match self.rescue_assessment(session) {
            crate::abandonment_safety::RescueAssessment::Commit(commit) => commit,
            crate::abandonment_safety::RescueAssessment::NothingToRescue => {
                return RescueDecision::NotApplicable;
            }
            crate::abandonment_safety::RescueAssessment::Uncommitted => {
                crate::phase_telemetry::add("session_rescue_skipped_uncommitted", Duration::ZERO);
                return RescueDecision::NotApplicable;
            }
            crate::abandonment_safety::RescueAssessment::MultipleTips => {
                crate::phase_telemetry::add("session_rescue_skipped_multiple_tips", Duration::ZERO);
                return RescueDecision::NotApplicable;
            }
            crate::abandonment_safety::RescueAssessment::NotExamined => {
                crate::phase_telemetry::add("session_rescue_skipped_not_examined", Duration::ZERO);
                return RescueDecision::NotApplicable;
            }
        };
        let now = crate::clock::epoch_ms();
        if let Some(until) = self.rescue_backoff_until(session.id)
            && until > now
        {
            crate::phase_telemetry::add("session_rescue_backoff_held", Duration::ZERO);
            return RescueDecision::Keep {
                revisit_at_ms: Some(until),
            };
        }
        if process_table.rescues_started() >= MAX_RESCUES_PER_PASS {
            crate::phase_telemetry::add("session_rescue_deferred_pass_limit", Duration::ZERO);
            return RescueDecision::Keep {
                revisit_at_ms: None,
            };
        }
        let wait_secs = match deadline {
            Some(deadline) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left < min_time_left() {
                    crate::phase_telemetry::add("session_rescue_deferred_deadline", Duration::ZERO);
                    return RescueDecision::Keep {
                        revisit_at_ms: None,
                    };
                }
                left.as_secs().min(PUSH_WAIT_MAX_SECS)
            }
            None => PUSH_WAIT_MAX_SECS,
        };
        process_table.note_rescue_started();
        match self.push_and_verify_rescue(session, &commit, wait_secs) {
            Ok(rescued) => {
                crate::phase_telemetry::add("session_rescue_verified", Duration::ZERO);
                self.clear_rescue_backoff(session.id);
                RescueDecision::Rescued(rescued)
            }
            Err(failure) => {
                crate::phase_telemetry::add(failure.counter(), Duration::ZERO);
                let until = self.record_rescue_failure(session.id, failure, now);
                RescueDecision::Keep {
                    revisit_at_ms: Some(until),
                }
            }
        }
    }

    fn rescue_backoff_until(&self, session_id: i64) -> Option<i64> {
        let raw = self.store_ref().meta_get(&backoff_key(session_id)).ok()??;
        serde_json::from_str::<serde_json::Value>(&raw)
            .ok()?
            .get("until_ms")?
            .as_i64()
    }

    fn clear_rescue_backoff(&mut self, session_id: i64) {
        // An absent record is a cleared one; a write that fails only leaves
        // a backoff that lapses by itself.
        if self
            .store_ref()
            .meta_get(&backoff_key(session_id))
            .ok()
            .flatten()
            .is_some()
        {
            if self
                .store()
                .meta_set(&backoff_key(session_id), "{}")
                .is_err()
            {
                crate::phase_telemetry::add("session_rescue_backoff_unrecorded", Duration::ZERO);
            }
        }
    }

    /// Record why a rescue failed and when to try again: one hour, doubling
    /// per consecutive failure, at most a day. Returns that time.
    fn record_rescue_failure(&mut self, session_id: i64, failure: Failure, now_ms: i64) -> i64 {
        let attempts = self
            .store_ref()
            .meta_get(&backoff_key(session_id))
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|value| value.get("attempts").and_then(serde_json::Value::as_u64))
            .unwrap_or(0);
        let delay = BACKOFF_BASE_MS
            .saturating_mul(1_i64 << attempts.min(5))
            .min(BACKOFF_MAX_MS);
        let until = now_ms.saturating_add(delay);
        let record = serde_json::json!({
            "until_ms": until,
            "attempts": attempts + 1,
            "reason": failure.code(),
            "at_ms": now_ms,
        });
        if self
            .store()
            .meta_set(&backoff_key(session_id), &record.to_string())
            .is_err()
        {
            crate::phase_telemetry::add("session_rescue_backoff_unrecorded", Duration::ZERO);
        }
        until
    }

    /// Push `commit` to its rescue ref and read it back from the remote.
    fn push_and_verify_rescue(
        &mut self,
        session: &Session,
        commit: &str,
        wait_secs: u64,
    ) -> Result<RescuedRef, Failure> {
        let (primary, suffixed) =
            rescue_ref_names(session.id, commit).ok_or(Failure::PushFailed)?;
        let remote = RESCUE_REMOTE;
        if !self
            .repo_handle()
            .remotes()
            .unwrap_or_default()
            .iter()
            .any(|name| name == remote)
        {
            return Err(Failure::NoOrigin);
        }
        let target = self
            .repo_handle()
            .resolve_remote_target(remote, None)
            .map_err(|_| Failure::TargetUnresolved)?;
        let (reference, present) = {
            let _span = crate::phase_telemetry::span("session_rescue_verify_before");
            let observed = self.remote_rescue_tips(remote, &[primary.clone(), suffixed.clone()])?;
            let at = |name: &str| observed.get(name).cloned().flatten();
            match at(&primary) {
                None => (primary, false),
                Some(tip) if tip.eq_ignore_ascii_case(commit) => (primary, true),
                Some(_) => match at(&suffixed) {
                    None => (suffixed, false),
                    Some(tip) if tip.eq_ignore_ascii_case(commit) => (suffixed, true),
                    Some(_) => return Err(Failure::RefConflict),
                },
            }
        };
        if !present {
            self.push_rescue_ref(session, &target, commit, &reference, wait_secs)?;
        }
        let _span = crate::phase_telemetry::span("session_rescue_verify");
        let observed = self.remote_rescue_tips(remote, std::slice::from_ref(&reference))?;
        match observed.get(&reference).cloned().flatten() {
            Some(tip) if tip.eq_ignore_ascii_case(commit) => Ok(RescuedRef {
                remote: remote.to_string(),
                reference,
                commit: commit.to_ascii_lowercase(),
            }),
            _ => Err(Failure::NotVerified),
        }
    }

    fn remote_rescue_tips(
        &self,
        remote: &str,
        references: &[String],
    ) -> Result<std::collections::BTreeMap<String, Option<String>>, Failure> {
        debug_assert!(
            references
                .iter()
                .all(|reference| reference.starts_with(RESCUE_REF_PREFIX))
        );
        self.repo_handle()
            .remote_ref_oids(remote, references)
            .map_err(|_| Failure::RemoteAsk)
    }

    /// The coordinated, non-force create of one rescue ref.
    fn push_rescue_ref(
        &mut self,
        session: &Session,
        target: &crate::ResolvedRemoteTarget,
        commit: &str,
        reference: &str,
        wait_secs: u64,
    ) -> Result<(), Failure> {
        // The one place a rescue writes: the destination must be a rescue ref.
        if !reference.starts_with(RESCUE_REF_PREFIX) || reference.contains("refs/heads/") {
            return Err(Failure::PushFailed);
        }
        let _span = crate::phase_telemetry::span("session_rescue_push");
        // From the session's own checkout, so a hook that looks at the working
        // tree judges the session's commit; its checkout missing, from the
        // primary checkout (the objects are shared).
        let session_checkout = std::path::PathBuf::from(&session.worktree_path);
        let cwd = if session_checkout.is_dir() {
            session_checkout
        } else {
            self.main_root().to_path_buf()
        };
        let report = self.run_coordinated_operation_at_with_wait(
            CoordinatedCommand {
                session_id: session.id,
                provider: OperationProvider::Git,
                repository: None,
                resolved_target: Some(target.clone()),
                // The broker derives the reserved `session-rescue:` scope
                // from this exact command line; it cannot be declared.
                scope: None,
                declared_effect: Some(OperationEffect::Write),
                destructive_confirmed: false,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some(AUTHORIZATION.to_string()),
                args: vec![
                    "push".into(),
                    target.remote_name.clone(),
                    format!("{commit}:{reference}"),
                ],
            },
            &cwd,
            QueueWait::Seconds(wait_secs),
        );
        match report {
            Ok(report) if report.ok() => {
                crate::phase_telemetry::add("session_rescue_pushed", Duration::ZERO);
                Ok(())
            }
            Ok(report) if report.operation.status == crate::OperationStatus::OutcomeUnknown => {
                Err(Failure::PushUnknown)
            }
            Ok(report) => {
                // Read from the coordinator's own outcome, not from stderr: a
                // pre-push hook that ended the push (Git's trace shows the
                // hook failed) journals that no ref update was sent. Network,
                // authentication and timeout failures never carry it.
                let refused = report
                    .operation
                    .details_json
                    .as_deref()
                    .and_then(|details| serde_json::from_str::<serde_json::Value>(details).ok())
                    .is_some_and(|details| {
                        details.get("failure_class").is_none()
                            && details["push_reconciliation"]["evidence"]["remote_write_contact"]
                                .as_str()
                                == Some("not_contacted")
                    });
                if refused {
                    Err(Failure::HookRefused)
                } else {
                    Err(Failure::PushFailed)
                }
            }
            // A hook the broker ran ahead of the push (`hooks_outside_lock`)
            // refused it before it was journaled as a push.
            Err(error) if error.to_string().contains("pre-push hook refused") => {
                Err(Failure::HookRefused)
            }
            Err(_) => Err(Failure::PushFailed),
        }
    }
}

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
