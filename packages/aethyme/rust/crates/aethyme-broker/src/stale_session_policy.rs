//! How long a stale session whose holder is gone waits before the
//! abandonment window closes it, by what closing it would put at risk.
//!
//! The abandonment window (`[retention] session_abandoned_after_hours`) is
//! the earliest such a session may close. Past it, the session's work decides
//! the rest (`[cleanup]` in `.aethyme/config.toml`):
//!
//! - `landed`: every commit is on the fetched default branch, the session
//!   never committed past its diff base, or every recorded pull request
//!   merged (`stale_landed_close_after_hours`, default 24);
//! - `pushed_unmerged`: the session branch's remote-tracking ref contains
//!   HEAD, but the work has not landed (`stale_pushed_close_after_hours`,
//!   default 72); the close leaves the branch and the pull request alone;
//! - `unpushed`: commits no remote-tracking ref holds, uncommitted or
//!   untracked content, or evidence that could not be read
//!   (`stale_unpushed_close_after_hours`, default 168); the checkout is then
//!   retired only through the recovery-archive path.
//!
//! The class is the more protective of what HEAD and the session branch's
//! tip each show, so a detached or switched checkout cannot hide commits.
//!
//! Closing deletes nothing in any class. A session holding work (the last two
//! classes) closes only after a closing-soon broker note has stood for
//! `stale_closing_notice_hours` (default 24) with no activity since; a note
//! that cannot be written keeps the session. A live or unknown holder keeps
//! every class open; that is decided by the close path. `stale_session_auto_close
//! = false` turns the abandonment and no-work windows off.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

mod bookkeeping;
mod checkout_times;
mod class_records;
mod classify;
mod closing_notes;
mod evidence;
mod judged_at;
mod keep_records;
mod keys;
mod process_table_history;
mod windows;
mod work_class;

use bookkeeping::update_without_waiting;
pub(crate) use checkout_times::read_checkout_times;
pub(crate) use checkout_times::record_early_close;
pub(crate) use checkout_times::record_resume_after_early_close;
pub(crate) use class_records::read_class_records;
pub(crate) use class_records::remember_class;
pub(crate) use closing_notes::closing_soon_note;
pub(crate) use closing_notes::closing_soon_note_write_fails_for_test;
pub(crate) use closing_notes::latest_closing_soon_note;
pub(crate) use judged_at::abandonment_last_judged_at;
use judged_at::meta_ms;
pub(crate) use judged_at::record_abandonment_judged;
pub(crate) use keep_records::read_keep_records;
pub(crate) use keep_records::remember_keep;
pub(crate) use keys::is_policy_key;
pub(crate) use keys::parse_hours;
pub(crate) use keys::parse_rescue_days;
pub(crate) use keys::validate_key;
pub(crate) use process_table_history::last_pass_process_table_denied;
pub(crate) use process_table_history::process_table_denied_since;
pub(crate) use process_table_history::record_process_table_observation;

/// `[cleanup]` key: idle hours before a landed stale session closes.
pub(crate) const LANDED_KEY: &str = "stale_landed_close_after_hours";

/// `[cleanup]` key: idle hours before a pushed but unmerged session closes.
pub(crate) const PUSHED_KEY: &str = "stale_pushed_close_after_hours";

/// `[cleanup]` key: idle hours before a session with unpushed or
/// uncommitted work closes.
pub(crate) const UNPUSHED_KEY: &str = "stale_unpushed_close_after_hours";

/// `[cleanup]` key: hours a closing-soon note stands before the close.
pub(crate) const NOTICE_KEY: &str = "stale_closing_notice_hours";

/// `[cleanup]` key: `false` keeps every session the abandonment and no-work
/// windows would close.
pub(crate) const AUTO_CLOSE_KEY: &str = "stale_session_auto_close";

/// `[cleanup]` key: whole days a session with committed, unpushed work must
/// have been idle before its head is pushed to a rescue ref and the session
/// closed (`0` disables the rescue).
pub(crate) const RESCUE_KEY: &str = "rescue_unpushed_after_days";

/// Default for [`RESCUE_KEY`].
pub(crate) const DEFAULT_RESCUE_DAYS: i64 = 3;

/// Longest [`RESCUE_KEY`] accepts: ten years of days is no policy, a year is.
const MAX_RESCUE_DAYS: i64 = 365;

// Safety comes from saving the work, not from waiting: landed, merged and
// no-commit sessions close after 4 h idle, pushed-unmerged after a day
// (branch and pull request untouched), unpushed or uncommitted after a day
// through the verified recovery archive. The closing-soon notice is counted
// inside these windows, not added on top. (Before: 24 h, 72 h, 168 h, 24 h.)
pub(crate) const DEFAULT_LANDED_HOURS: i64 = 4;

pub(crate) const DEFAULT_PUSHED_HOURS: i64 = 24;

pub(crate) const DEFAULT_UNPUSHED_HOURS: i64 = 24;

pub(crate) const DEFAULT_NOTICE_HOURS: i64 = 4;

/// Longest window a key accepts: one year.
const MAX_HOURS: i64 = 8_760;

const HOUR_MS: i64 = 3_600_000;

/// Meta key holding the class and due time of every stale session the
/// abandonment window classified, for `broker status`.
pub(crate) const CLASSES_META_KEY: &str = "stale_sessions.classes";

/// Meta key: the last working-tree check per stale session (JSON: session id
/// to [`CleanCheck`]).
pub(crate) const CLEAN_CACHE_META_KEY: &str = "stale_sessions.clean_checks";

/// How long a remembered working-tree check stands while nothing it is
/// keyed by changed.
pub(crate) const CLEAN_CACHE_TTL_MS: i64 = 6 * HOUR_MS;

/// Remembered working-tree checks at most; the lowest ids go first.
const CLEAN_CACHE_MAX: usize = 4_096;

/// Whether a classification may use a remembered working-tree answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TreeCheck {
    /// Yes: the class only decides that a session is not closable yet, or
    /// the order of work.
    MayRemember,
    /// No: the class decides a close; the tree is asked now.
    Fresh,
}

/// One remembered working-tree check.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CleanCheck {
    /// HEAD, branch tip, index size and modification time when checked.
    pub key: String,
    pub clean: bool,
    pub at_ms: i64,
}

/// Sessions [`CLASSES_META_KEY`] remembers at most (the newest ids).
const CLASSES_MAX: usize = 4_096;

/// Meta keys: when a retirement pass last saw the complete process table,
/// and when one was last refused it.
pub(crate) const PROCESS_TABLE_OBSERVED_META_KEY: &str = "stale_sessions.process_table_observed_at";

pub(crate) const PROCESS_TABLE_DENIED_META_KEY: &str = "stale_sessions.process_table_denied_at";

/// How long a refusal with no complete observation since stays in advice.
pub(crate) const PROCESS_TABLE_DENIED_ADVICE_MS: i64 = 24 * HOUR_MS;

/// Sender and fingerprint of the closing-soon note (one unread at most).
pub(crate) const CLOSING_SOON_NOTE_FINGERPRINT: &str = "session-closing-soon";

/// What closing a stale session would put at risk.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StaleWorkClass {
    Landed,
    PushedUnmerged,
    Unpushed,
}

/// The per-class windows, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StaleSessionPolicy {
    pub landed_ms: i64,
    pub pushed_ms: i64,
    pub unpushed_ms: i64,
    pub notice_ms: i64,
    /// `stale_session_auto_close`.
    pub auto_close: bool,
    /// `rescue_unpushed_after_days`, in milliseconds; `0` is off.
    pub rescue_ms: i64,
}

impl Default for StaleSessionPolicy {
    fn default() -> Self {
        Self {
            landed_ms: DEFAULT_LANDED_HOURS * HOUR_MS,
            pushed_ms: DEFAULT_PUSHED_HOURS * HOUR_MS,
            unpushed_ms: DEFAULT_UNPUSHED_HOURS * HOUR_MS,
            notice_ms: DEFAULT_NOTICE_HOURS * HOUR_MS,
            auto_close: true,
            rescue_ms: DEFAULT_RESCUE_DAYS * 24 * HOUR_MS,
        }
    }
}

/// What one class's window and the closing-soon note allow now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StaleClassVerdict {
    /// The session may close.
    Due { due_at_ms: i64 },
    /// Not yet; judge it again at `revisit_at_ms`.
    NotDue { due_at_ms: i64, revisit_at_ms: i64 },
    /// It holds work, its notice period has begun and no note stands since
    /// its last activity: leave one, and close no earlier than `due_at_ms`.
    NeedsNotice { due_at_ms: i64 },
}

/// One remembered classification, for `broker status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ClassRecord {
    pub class: StaleWorkClass,
    pub due_at_ms: i64,
}

const BOOKKEEPING_RETRY_PAUSE: Duration = Duration::from_millis(50);

/// Each open session's last abandonment keep: why the abandonment lane kept
/// it the last time it judged it, and when.
pub(crate) const LAST_KEEP_META_KEY: &str = "stale_sessions.last_keep";

/// When the abandonment lane last judged a session (kept for a reason other
/// than a refused process listing, or closed).
pub(crate) const LAST_JUDGED_META_KEY: &str = "stale_sessions.abandonment_last_judged_at";

/// Nothing judged for this long while sessions are due is reported.
pub(crate) const ABANDONMENT_LANE_IDLE_ADVICE_MS: i64 = HOUR_MS;

/// One session's last abandonment keep.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct KeepRecord {
    pub reason: String,
    pub at_ms: i64,
}

/// Checkouts whose session the early-close rule closed, and when
/// (`{checkout path: at_ms}`).
pub(crate) const EARLY_CLOSED_META_KEY: &str = "stale_sessions.early_closed";

/// Checkouts reused (`start --reuse`) within [`EARLY_RESUME_WINDOW_MS`] of
/// an early close, and when.
pub(crate) const EARLY_RESUMED_META_KEY: &str = "stale_sessions.early_resumed";

/// A resume this soon after an early close says the session was still
/// wanted.
pub(crate) const EARLY_RESUME_WINDOW_MS: i64 = 24 * HOUR_MS;

thread_local! {
    /// Whether the last retirement pass on this thread was refused every
    /// process listing it tried.
    static LAST_PASS_DENIED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    static FAIL_NEXT_NOTE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The next closing-soon note write fails, as a full disk or a locked
/// database would make it.
#[cfg(test)]
pub(crate) fn fail_next_closing_soon_note_for_test() {
    FAIL_NEXT_NOTE.with(|fail| fail.set(true));
}

impl crate::Broker {
    /// Classify a stale session's work. Read-only Git, never a fetch: a
    /// remote-tracking ref older than the remote only makes the class more
    /// conservative.
    #[cfg(test)]
    pub(crate) fn stale_work_class(&self, session: &crate::Session) -> StaleWorkClass {
        self.stale_work_class_with(session, TreeCheck::MayRemember)
    }

    /// [`Self::stale_work_class`] with a working-tree status taken now
    /// whenever refs alone would class the session below unpushed: what a
    /// close decision uses. A remembered clean answer never closes a
    /// session; it only says one is not closable yet, or orders work.
    #[cfg(test)]
    pub(crate) fn stale_work_class_fresh(&self, session: &crate::Session) -> StaleWorkClass {
        self.stale_work_class_with(session, TreeCheck::Fresh)
    }

    #[cfg(test)]
    fn stale_work_class_with(&self, session: &crate::Session, tree: TreeCheck) -> StaleWorkClass {
        self.stale_work_class_examined(session, tree).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A committed repository with a local `origin`, and a broker on it.
    fn repository() -> (
        tempfile::TempDir,
        crate::test_storage::TestStorage,
        crate::Broker,
    ) {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repository");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.name", "Stale policy test"]);
        git(
            &root,
            &["config", "user.email", "stale-policy@example.invalid"],
        );
        std::fs::write(root.join(".gitignore"), "/.aethyme/\n").unwrap();
        git(&root, &["add", ".gitignore"]);
        git(&root, &["commit", "-qm", "fixture"]);
        aethyme_testkit::ensure_origin(&root);
        let storage = crate::test_storage::TestStorage::new();
        let broker = storage.open(&root).unwrap();
        (owner, storage, broker)
    }

    fn git(root: &Path, args: &[&str]) {
        let mut command = std::process::Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        let output = command.args(args).current_dir(root).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn keep_records_and_the_last_judged_stamp_are_kept_per_session() {
        let (_owner, _storage, mut broker) = repository();
        let keep = |reason: &str| {
            Some(KeepRecord {
                reason: reason.into(),
                at_ms: 10,
            })
        };
        remember_keep(broker.store(), 7, keep("lease_held"));
        remember_keep(broker.store(), 8, keep("deadline_reached"));
        assert_eq!(read_keep_records(broker.store_ref()).len(), 2);
        remember_keep(broker.store(), 7, None);
        let records = read_keep_records(broker.store_ref());
        assert!(!records.contains_key(&7), "a closed session is forgotten");
        assert_eq!(records[&8].reason, "deadline_reached");
        assert_eq!(abandonment_last_judged_at(broker.store_ref()), None);
        record_abandonment_judged(broker.store(), 42);
        assert_eq!(abandonment_last_judged_at(broker.store_ref()), Some(42));
    }

    #[test]
    fn the_default_windows_are_four_hours_then_a_day() {
        let policy = StaleSessionPolicy::default();
        assert_eq!(policy.window_ms(StaleWorkClass::Landed), 4 * HOUR_MS);
        assert_eq!(
            policy.window_ms(StaleWorkClass::PushedUnmerged),
            24 * HOUR_MS
        );
        assert_eq!(policy.window_ms(StaleWorkClass::Unpushed), 24 * HOUR_MS);
        assert_eq!(policy.notice_ms, 4 * HOUR_MS);
        // The notice is counted inside the window: unpushed work is noted
        // at 20 h and closes at 24 h.
        let activity = 1_000 * HOUR_MS;
        assert_eq!(
            policy.judge(
                StaleWorkClass::Unpushed,
                activity,
                activity + 19 * HOUR_MS,
                None
            ),
            StaleClassVerdict::NotDue {
                due_at_ms: activity + 24 * HOUR_MS,
                revisit_at_ms: activity + 20 * HOUR_MS,
            }
        );
        assert_eq!(
            policy.judge(
                StaleWorkClass::Unpushed,
                activity,
                activity + 24 * HOUR_MS,
                Some(activity + 20 * HOUR_MS)
            ),
            StaleClassVerdict::Due {
                due_at_ms: activity + 24 * HOUR_MS
            }
        );
    }

    /// The windows these judgement tests were written against (the
    /// defaults before 4 h / 24 h): the judgement itself does not depend on
    /// which numbers are shipped.
    fn week_long_windows() -> StaleSessionPolicy {
        StaleSessionPolicy {
            landed_ms: 24 * HOUR_MS,
            pushed_ms: 72 * HOUR_MS,
            unpushed_ms: 168 * HOUR_MS,
            notice_ms: 24 * HOUR_MS,
            auto_close: true,
            rescue_ms: 0,
        }
    }

    #[test]
    fn a_class_closes_only_past_its_window() {
        let policy = week_long_windows();
        let activity = 1_000 * HOUR_MS;
        // Landed work needs no notice.
        assert_eq!(
            policy.judge(
                StaleWorkClass::Landed,
                activity,
                activity + 24 * HOUR_MS,
                None
            ),
            StaleClassVerdict::Due {
                due_at_ms: activity + 24 * HOUR_MS
            }
        );
        assert_eq!(
            policy.judge(
                StaleWorkClass::Landed,
                activity,
                activity + 23 * HOUR_MS,
                None
            ),
            StaleClassVerdict::NotDue {
                due_at_ms: activity + 24 * HOUR_MS,
                revisit_at_ms: activity + 24 * HOUR_MS,
            }
        );
        // Work is revisited when its notice period begins.
        let due = activity + 168 * HOUR_MS;
        assert_eq!(
            policy.judge(
                StaleWorkClass::Unpushed,
                activity,
                activity + 80 * HOUR_MS,
                None
            ),
            StaleClassVerdict::NotDue {
                due_at_ms: due,
                revisit_at_ms: due - 24 * HOUR_MS,
            }
        );
    }

    #[test]
    fn work_closes_only_after_a_note_has_stood_for_the_notice_period() {
        let policy = week_long_windows();
        let activity = 1_000 * HOUR_MS;
        let due = activity + 72 * HOUR_MS;
        let class = StaleWorkClass::PushedUnmerged;
        // Inside the notice period with no note: leave one, which must then
        // stand a full notice period.
        assert_eq!(
            policy.judge(class, activity, due - 2 * HOUR_MS, None),
            StaleClassVerdict::NeedsNotice {
                due_at_ms: due + 22 * HOUR_MS
            }
        );
        // Long past the window (the worker did not run, the host slept or
        // the clock jumped) with no note: still a note first, and a full
        // notice period from now.
        let late = due + 100 * HOUR_MS;
        assert_eq!(
            policy.judge(class, activity, late, None),
            StaleClassVerdict::NeedsNotice {
                due_at_ms: late + 24 * HOUR_MS
            }
        );
        // A note left late counts from when it was left.
        assert_eq!(
            policy.judge(class, activity, late + 23 * HOUR_MS, Some(late)),
            StaleClassVerdict::NotDue {
                due_at_ms: late + 24 * HOUR_MS,
                revisit_at_ms: late + 24 * HOUR_MS,
            }
        );
        assert_eq!(
            policy.judge(class, activity, late + 24 * HOUR_MS, Some(late)),
            StaleClassVerdict::Due {
                due_at_ms: late + 24 * HOUR_MS
            }
        );
        // A note older than the latest activity no longer counts.
        assert_eq!(
            policy.judge(class, activity, late, Some(activity - 1)),
            StaleClassVerdict::NeedsNotice {
                due_at_ms: late + 24 * HOUR_MS
            }
        );
        // With the notice off, work closes at its window.
        let silent = StaleSessionPolicy {
            notice_ms: 0,
            ..policy
        };
        assert_eq!(
            silent.judge(class, activity, due, None),
            StaleClassVerdict::Due { due_at_ms: due }
        );
    }

    #[test]
    fn the_windows_are_read_from_cleanup_and_validated() {
        let table: toml::Value = toml::from_str(
            "stale_landed_close_after_hours = 12\nstale_pushed_close_after_hours = 48\n\
             stale_unpushed_close_after_hours = 336\nstale_closing_notice_hours = 0\n\
             stale_session_auto_close = false\nauto_remove = true\n",
        )
        .unwrap();
        let policy = StaleSessionPolicy::from_cleanup_table(Some(&table)).unwrap();
        assert_eq!(policy.landed_ms, 12 * HOUR_MS);
        assert_eq!(policy.pushed_ms, 48 * HOUR_MS);
        assert_eq!(policy.unpushed_ms, 336 * HOUR_MS);
        assert_eq!(policy.notice_ms, 0);
        assert!(!policy.auto_close);
        assert!(StaleSessionPolicy::default().auto_close);
        assert_eq!(
            StaleSessionPolicy::from_cleanup_table(None).unwrap(),
            StaleSessionPolicy::default()
        );
        for invalid in [
            "stale_pushed_close_after_hours = 0",
            "stale_unpushed_close_after_hours = 9000",
            "stale_landed_close_after_hours = \"a day\"",
            "stale_closing_notice_hours = -1",
            "stale_session_auto_close = 1",
        ] {
            let table: toml::Value = toml::from_str(invalid).unwrap();
            assert!(
                StaleSessionPolicy::from_cleanup_table(Some(&table)).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn a_refusal_is_advised_until_a_pass_sees_the_table() {
        let (_owner, _storage, mut broker) = repository();
        let store = broker.store();
        let now = 10 * PROCESS_TABLE_DENIED_ADVICE_MS;
        assert_eq!(process_table_denied_since(store, now), None);
        record_process_table_observation(store, Some(false), now - 10);
        assert!(last_pass_process_table_denied());
        assert!(!last_pass_process_table_denied(), "reading resets it");
        assert_eq!(process_table_denied_since(store, now), Some(now - 10));
        assert_eq!(
            process_table_denied_since(store, now + PROCESS_TABLE_DENIED_ADVICE_MS),
            None,
            "an old refusal stops being advised"
        );
        record_process_table_observation(store, Some(true), now - 5);
        assert_eq!(process_table_denied_since(store, now), None);
        record_process_table_observation(store, None, now);
        assert_eq!(process_table_denied_since(store, now), None);
    }

    #[test]
    fn classifications_are_remembered_per_session() {
        let (_owner, _storage, mut broker) = repository();
        let store = broker.store();
        let record = ClassRecord {
            class: StaleWorkClass::PushedUnmerged,
            due_at_ms: 7,
        };
        remember_class(store, 42, record);
        assert_eq!(read_class_records(store).get(&42), Some(&record));
    }
}
