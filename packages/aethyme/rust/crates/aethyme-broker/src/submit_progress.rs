//! Live phase, position and progress of in-flight `broker submit` runs.
//!
//! A submit can legitimately wait for minutes: behind another submission's
//! verification slot, behind a gate's owner lock, or on a long gate. From the
//! outside that looked exactly like a hung process. Each running submit now
//! keeps one small record under `.aethyme/run/submits/`, so the submitting
//! terminal can say where it is in line and another terminal can tell a
//! waiting submit from a stuck one with `aethyme broker status`.
//!
//! Records are files, not database rows, on purpose: they describe a process
//! that is running right now, they must be readable while the broker database
//! is busy, and a crashed submit leaves a record whose PID is dead -- reported
//! as `alive: false` -- rather than a row some migration has to understand.

use crate::clock::epoch_ms;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

mod in_flight;
mod labels;
mod phases;
mod records;
mod timings;
mod waiting;

pub(crate) use in_flight::in_flight_for_sessions;
pub use in_flight::in_flight_submits;
#[cfg(test)]
use in_flight::in_flight_with;
#[cfg(test)]
use in_flight::scoped_records;
pub(crate) use labels::describe_position;
pub(crate) use labels::duration_label;
use labels::truncate;
use records::in_flight_records;
use records::read_records;
use records::submits_dir;
use timings::add_phase_duration;
pub(crate) use timings::take_phase_timings;
use waiting::heartbeat_loop;
use waiting::persist;

thread_local! {
    static COMPLETED_PHASE_TIMINGS: std::cell::RefCell<Option<std::collections::BTreeMap<String, u64>>> = const { std::cell::RefCell::new(None) };
}

/// Learning whether a submission has anything left to verify, before the
/// lease audit.
pub(crate) const PHASE_CONTENT_CHECK: &str = "checking for content to verify";

/// No progress for this long marks a running submit as possibly stalled.
///
/// Every wait in the submit path reports at least every heartbeat interval
/// (30 s by default) and a running gate prints `running... Ns` on the same
/// cadence, so a submit that is merely waiting never gets near this. Silence
/// for five minutes means one step -- a git command, a lease refresh -- has
/// been running that long without a sign of life.
pub const SUBMIT_STALL_AFTER: Duration = Duration::from_secs(5 * 60);

/// The phase a submit holds the verification slot in.
pub(crate) const PHASE_VERIFYING: &str = "verifying the merged tree";

/// The phase a submit waits for the verification slot in.
pub(crate) const PHASE_WAITING_FOR_SLOT: &str = "waiting for a verification slot";

/// What one running submit last said about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmitProgressRecord {
    pub session_id: i64,
    pub pid: i64,
    pub started_at_ms: i64,
    pub phase: String,
    pub phase_started_at_ms: i64,
    /// Last time the submit did something observable (a gate line, a wait
    /// tick). The silence heartbeat does not move this.
    pub last_progress_at_ms: i64,
    pub last_progress: String,
}

/// Where a waiting submit stands among the submits wanting the same slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WaitPosition {
    /// 1-based place among the live submits waiting for a verification slot,
    /// oldest wait first.
    pub position: usize,
    pub waiting: usize,
    /// Live submits currently holding a verification slot.
    pub holders: Vec<SlotHolder>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SlotHolder {
    pub session_id: i64,
    pub held_for_ms: i64,
    pub last_progress: String,
}

/// One in-flight submit as `broker status` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InFlightSubmit {
    pub session_id: i64,
    pub pid: i64,
    pub phase: String,
    pub elapsed_ms: i64,
    pub phase_elapsed_ms: i64,
    pub last_progress: String,
    pub last_progress_age_ms: i64,
    /// False when the submitting process is gone: a crashed submit's record.
    pub alive: bool,
    /// Dead, or alive without progress for [`SUBMIT_STALL_AFTER`].
    pub possibly_stalled: bool,
    pub stall_after_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<WaitPosition>,
}

struct Shared {
    path: PathBuf,
    record: SubmitProgressRecord,
    /// Last time anything was printed for this submit, heartbeat included.
    last_printed_ms: i64,
    phase_started: Instant,
    timing_phase: String,
    phase_timings_ms: std::collections::BTreeMap<String, u64>,
}

/// The record of the submit running in this process. Dropping it removes the
/// record, so only a crashed submit leaves one behind.
pub(crate) struct SubmitProgress {
    shared: Arc<Mutex<Shared>>,
    stop: Option<mpsc::Sender<()>>,
    heartbeat: Option<JoinHandle<()>>,
}

impl Drop for SubmitProgress {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.heartbeat.take()
            && thread.join().is_err()
        {
            eprintln!("Warning: submit progress heartbeat thread panicked");
        }
        if let Ok(mut shared) = self.shared.lock() {
            let phase = shared.timing_phase.clone();
            let elapsed = shared.phase_started.elapsed();
            add_phase_duration(&mut shared.phase_timings_ms, &phase, elapsed);
            let timings = std::mem::take(&mut shared.phase_timings_ms);
            COMPLETED_PHASE_TIMINGS.with(|slot| *slot.borrow_mut() = Some(timings));
        }
        if let Ok(shared) = self.shared.lock()
            && let Err(error) = std::fs::remove_file(&shared.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("Warning: cannot remove submit progress record: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submit_phase_timings_survive_early_drop_and_do_not_record_arbitrary_phase_text() {
        let root = tempfile::tempdir().unwrap();
        let progress = SubmitProgress::start(root.path(), 41, Duration::from_secs(3600));
        progress.phase("planning the submission");
        progress.subphase("untrusted phase text");
        assert_eq!(
            in_flight_submits(root.path(), epoch_ms())[0].phase,
            "planning the submission"
        );
        drop(progress);
        let timings = take_phase_timings().unwrap();
        assert!(timings.contains_key("starting"));
        assert!(timings.contains_key("planning"));
        assert!(timings.contains_key("other"));
        assert!(!timings.contains_key("untrusted phase text"));
        assert!(take_phase_timings().is_none());
    }

    #[test]
    fn repeated_submit_phases_are_accumulated() {
        let mut timings = std::collections::BTreeMap::new();
        add_phase_duration(&mut timings, "executing gates", Duration::from_millis(12));
        add_phase_duration(&mut timings, "executing gates", Duration::from_millis(9));
        assert_eq!(timings.get("gate_execution"), Some(&21));
    }

    fn record(session_id: i64, phase: &str, phase_started_at_ms: i64) -> SubmitProgressRecord {
        SubmitProgressRecord {
            session_id,
            pid: 100 + session_id,
            started_at_ms: phase_started_at_ms - 1_000,
            phase: phase.into(),
            phase_started_at_ms,
            last_progress_at_ms: phase_started_at_ms,
            last_progress: format!("gate cargo-test running... (s{session_id})"),
        }
    }

    fn write(root: &Path, record: &SubmitProgressRecord) {
        let dir = submits_dir(root);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("session-{}.json", record.session_id)),
            serde_json::to_vec(record).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn waiting_submits_get_their_place_in_line_and_the_slot_holders() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), &record(812, PHASE_VERIFYING, 10_000));
        write(root.path(), &record(813, PHASE_WAITING_FOR_SLOT, 20_000));
        write(root.path(), &record(814, PHASE_WAITING_FOR_SLOT, 15_000));
        let submits = in_flight_with(root.path(), 200_000, |_| true);

        let position = |session: i64| {
            submits
                .iter()
                .find(|s| s.session_id == session)
                .and_then(|s| s.position.clone())
        };
        assert_eq!(position(812), None, "the holder is not waiting");
        let first = position(814).expect("814 waits");
        let second = position(813).expect("813 waits");
        assert_eq!((first.position, first.waiting), (1, 2), "oldest wait first");
        assert_eq!((second.position, second.waiting), (2, 2));
        assert_eq!(second.holders.len(), 1);
        assert_eq!(second.holders[0].session_id, 812);
        assert_eq!(second.holders[0].held_for_ms, 190_000);
        let line = describe_position(&second);
        assert!(
            line.starts_with(
                "position 2 of 2 waiting, slots held by session 812 (verifying for 3m10s"
            ),
            "{line}"
        );
    }

    #[test]
    fn routine_scope_reads_only_requested_ids_and_refuses_payload_rebinding() {
        let ids = std::collections::BTreeSet::from([2, 3]);
        let mut observed = Vec::new();
        let records = scoped_records(&ids, |id| {
            observed.push(id);
            Some(record(if id == 3 { 99 } else { id }, PHASE_VERIFYING, 1))
        });
        assert_eq!(observed, [2, 3]);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].session_id, 2);
    }

    #[test]
    fn routine_scope_does_not_enumerate_history_and_bounds_record_bytes() {
        let root = tempfile::tempdir().unwrap();
        for id in 1..=100 {
            write(root.path(), &record(id, PHASE_VERIFYING, 1));
        }
        let selected = in_flight_for_sessions(root.path(), 2, [2, 2, 0, -1]);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].session_id, 2);
        std::fs::write(
            submits_dir(root.path()).join("session-2.json"),
            vec![b' '; 65_537],
        )
        .unwrap();
        assert!(in_flight_for_sessions(root.path(), 2, [2]).is_empty());
        assert!(submits_dir(root.path()).join("session-100.json").exists());
        #[cfg(unix)]
        {
            let alias = submits_dir(root.path()).join("session-101.json");
            std::os::unix::fs::symlink("session-1.json", &alias).unwrap();
            assert!(in_flight_for_sessions(root.path(), 2, [101]).is_empty());
        }
    }

    #[test]
    fn routine_status_omits_closed_submit_history_but_explicit_refresh_retains_it() {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repo");
        let home = owner.path().join("home");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&home).unwrap();
        let empty_config = home.join("empty.gitconfig");
        std::fs::write(&empty_config, "").unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec![
                "config",
                "core.excludesFile",
                empty_config.to_str().unwrap(),
            ],
            vec!["commit", "--allow-empty", "-qm", "fixture"],
        ] {
            let mut command = std::process::Command::new("git");
            for (key, _) in
                std::env::vars_os().filter(|(key, _)| key.to_string_lossy().starts_with("GIT_"))
            {
                command.env_remove(key);
            }
            let output = command
                .args(["-c", "maintenance.auto=false", "-c", "gc.auto=0"])
                .args(args)
                .current_dir(&root)
                .env("HOME", &home)
                .env("GIT_CONFIG_GLOBAL", &empty_config)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", "fixture")
                .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
                .env("GIT_COMMITTER_NAME", "fixture")
                .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let session = broker.start_worktree("old completed task", None).unwrap();
        broker
            .store()
            .set_session_status(session.id, crate::SessionStatus::Closed, None)
            .unwrap();
        let mut progress = record(session.id, PHASE_VERIFYING, 1);
        progress.pid = 2_000_000_000;
        assert!(
            !crate::broker::pid_alive(progress.pid),
            "synthetic unused PID unexpectedly exists"
        );
        write(&root, &progress);
        let path = submits_dir(&root).join(format!("session-{}.json", session.id));
        let before = std::fs::read(&path).unwrap();
        let now = epoch_ms();
        let brief = broker.status_brief_snapshot(now).unwrap();
        assert!(
            !brief
                .advice
                .iter()
                .any(|advice| advice.id == "submit.possibly-stalled")
        );
        let routine = broker.status_current_snapshot(now).unwrap();
        assert!(routine.in_flight_submits.is_empty());
        assert!(
            !routine
                .advice
                .iter()
                .any(|advice| advice.id == "submit.possibly-stalled")
        );
        let audit = broker.status_snapshot(now).unwrap();
        assert!(
            audit
                .in_flight_submits
                .iter()
                .any(|submit| submit.session_id == session.id)
        );
        assert!(
            audit
                .advice
                .iter()
                .any(|advice| advice.id == "submit.possibly-stalled")
        );
        assert_eq!(
            std::fs::read(path).unwrap(),
            before,
            "observation must preserve historical evidence"
        );
    }

    #[test]
    fn a_dead_submitter_or_a_silent_one_is_flagged_as_possibly_stalled() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), &record(1, "simulating the merge", 0));
        write(root.path(), &record(2, "simulating the merge", 0));
        let stall = SUBMIT_STALL_AFTER.as_millis() as i64;

        let quiet = in_flight_with(root.path(), stall - 1, |pid| pid != 102);
        let one = quiet.iter().find(|s| s.session_id == 1).unwrap();
        let two = quiet.iter().find(|s| s.session_id == 2).unwrap();
        assert!(one.alive && !one.possibly_stalled, "alive and recent");
        assert!(!two.alive && two.possibly_stalled, "dead submitter");

        let late = in_flight_with(root.path(), stall, |_| true);
        assert!(
            late.iter().all(|s| s.possibly_stalled),
            "silent past the threshold"
        );
    }

    #[test]
    fn a_dead_holder_is_not_counted_as_holding_or_waiting() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), &record(5, PHASE_VERIFYING, 0));
        write(root.path(), &record(6, PHASE_WAITING_FOR_SLOT, 0));
        write(root.path(), &record(7, PHASE_WAITING_FOR_SLOT, 1));
        let submits = in_flight_with(root.path(), 10, |pid| pid != 105 && pid != 106);
        let seven = submits.iter().find(|s| s.session_id == 7).unwrap();
        let position = seven.position.clone().unwrap();
        assert_eq!((position.position, position.waiting), (1, 1));
        assert!(position.holders.is_empty());
    }

    #[test]
    fn the_record_follows_the_submit_and_disappears_when_it_ends() {
        let root = tempfile::tempdir().unwrap();
        let progress = SubmitProgress::start(root.path(), 42, Duration::from_secs(3600));
        progress.phase(PHASE_WAITING_FOR_SLOT);
        progress.progress("gate unit pass in 3s", false);
        let submits = in_flight_submits(root.path(), epoch_ms());
        assert_eq!(submits.len(), 1);
        assert_eq!(submits[0].session_id, 42);
        assert_eq!(submits[0].phase, PHASE_WAITING_FOR_SLOT);
        assert_eq!(submits[0].last_progress, "gate unit pass in 3s");
        assert!(submits[0].alive);
        drop(progress);
        assert!(in_flight_submits(root.path(), epoch_ms()).is_empty());
    }

    #[test]
    fn the_heartbeat_does_not_count_as_progress() {
        let root = tempfile::tempdir().unwrap();
        let progress = SubmitProgress::start(root.path(), 9, Duration::from_millis(20));
        // Wait for the heartbeat to print rather than for a fixed time: on a
        // loaded runner the heartbeat thread may not be scheduled within any
        // short sleep, and what is under test is what a print leaves behind.
        let deadline = Instant::now() + Duration::from_secs(30);
        let shared = loop {
            let shared = progress.shared.lock().unwrap();
            if shared.last_printed_ms > shared.record.started_at_ms {
                break shared;
            }
            drop(shared);
            assert!(
                Instant::now() < deadline,
                "the heartbeat did not print within 30 s"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(
            shared.record.last_progress_at_ms, shared.record.started_at_ms,
            "a heartbeat must not move last progress, or a hung step never looks stalled"
        );
    }
}
