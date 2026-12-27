//! Where a command's time went, recorded from wherever the work happens.
//!
//! A command's metric line used to carry phases only when its CLI entry point
//! assembled them by hand, so the commands nobody had instrumented (`status`,
//! `agents`, `finish`, `sync`, `cleanup`, `prepare`, `leases claim`, `git`,
//! `gh`: 22% of calls and 38% of recorded time on 2026-11-11) reported a duration and
//! nothing else. Spans opened here need no plumbing: the command runner
//! installs a recorder, any code on the command's threads adds to it, and the
//! runner writes what accumulated.
//!
//! Spans are totals, not a partition. They nest (a `lease_refresh` contains
//! `subprocess_git` time) and worker threads add to the same total, so a span
//! can exceed the command's wall time and spans must not be summed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

mod accumulate;
mod attribution;
mod breakdown;
mod clock;
mod current;
mod fields;
mod git_calls;
mod intervals;
mod measurements;
mod open_spans;
mod recorder;
pub(crate) use git_calls::git_caller;
mod spans;
mod totals;

pub(crate) use breakdown::add_breakdown;
use clock::duration_nanos;
use clock::monotonic_offset_ns;
pub(crate) use current::active;
pub(crate) use current::install;
pub(crate) use fields::add_distinct;
pub(crate) use fields::attach;
pub(crate) use fields::attach_bounded_sample;
pub(crate) use measurements::add;
pub(crate) use measurements::add_keyed;
use measurements::record;
pub(crate) use measurements::value;
pub(crate) use spans::span;
pub(crate) use spans::{measured_output, subprocess_span};

#[derive(Clone, Default)]
struct Totals {
    micros: u64,
    count: u64,
}

#[derive(Clone, Copy)]
struct OpenSpanState {
    name: &'static str,
    started: Instant,
    thread_id: Option<u64>,
    parent_span_id: Option<u64>,
    bucket: crate::latency_attribution::Bucket,
}

#[derive(Clone, Copy)]
struct RecordedInterval {
    name: &'static str,
    started: Instant,
    ended: Instant,
    thread_id: u64,
    span_id: u64,
    parent_span_id: Option<u64>,
    bucket: crate::latency_attribution::Bucket,
}

#[derive(Clone, Default)]
struct Accumulated {
    totals: BTreeMap<&'static str, Totals>,
    attachments: BTreeMap<&'static str, serde_json::Value>,
    intervals: Vec<(Instant, Instant, bool)>,
    distinct: BTreeMap<&'static str, BTreeSet<i64>>,
    /// Spans opened and not yet dropped, by opening order: what an
    /// interrupted command was doing, and since when.
    open: BTreeMap<u64, OpenSpanState>,
    next_open: u64,
    latency_enabled: bool,
    latency_intervals: Vec<RecordedInterval>,
    latency_span_count: u64,
    latency_dropped_spans: u64,
    latency_censored_spans: u64,
    thread_ids: HashMap<ThreadId, u64>,
    next_thread_id: u64,
}

/// A span still open when a command was interrupted.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OpenSpan {
    pub(crate) name: &'static str,
    pub(crate) elapsed: Duration,
}

/// One command's accumulated spans, shared with its worker threads.
#[derive(Clone)]
pub(crate) struct Recorder(Arc<Mutex<Accumulated>>, Option<u64>);

thread_local! {
    static ACTIVE: std::cell::RefCell<Option<Recorder>> = const { std::cell::RefCell::new(None) };
}

/// Restores the thread's previous recorder when dropped.
pub(crate) struct Installed(Option<Recorder>);

impl Drop for Installed {
    fn drop(&mut self) {
        ACTIVE.with(|active| *active.borrow_mut() = self.0.take());
    }
}

/// Adds its lifetime to the named span when dropped.
pub(crate) struct Span {
    name: &'static str,
    started: Instant,
    /// Where this span is registered as open, so an interrupted command can
    /// say which spans it was inside.
    open: Option<(Recorder, u64)>,
    /// A Git child's subcommand key: on drop the span's time is also added
    /// to the `git_child_by_subcommand` breakdown.
    git_subcommand: Option<&'static str>,
    git_call: Option<String>,
    span_id: Option<u64>,
    thread_id: Option<u64>,
    parent_span_id: Option<u64>,
    bucket: crate::latency_attribution::Bucket,
}

impl Drop for Span {
    fn drop(&mut self) {
        let ended = Instant::now();
        // Registered as open: close it and add its time under one lock, in
        // the recorder it was opened in.
        if let Some((recorder, id)) = self.open.take() {
            if let Ok(mut accumulated) = recorder.0.lock() {
                accumulated.open.remove(&id);
                accumulated.add(self.name, self.started, ended);
                if let Some(thread_id) = self.thread_id {
                    accumulated.add_latency_interval(RecordedInterval {
                        name: self.name,
                        started: self.started,
                        ended,
                        thread_id,
                        span_id: self.span_id.unwrap_or(id),
                        parent_span_id: self.parent_span_id,
                        bucket: self.bucket,
                    });
                }
                // The same recorder and lock as `subprocess_git`, so the
                // breakdown and the total cannot diverge.
                if let Some(key) = &self.git_call {
                    accumulated.add_keyed(
                        "git_child_by_operation",
                        key,
                        ended.saturating_duration_since(self.started),
                    );
                }
                if let Some(key) = self.git_subcommand {
                    accumulated.add_keyed(
                        "git_child_by_subcommand",
                        key,
                        ended.saturating_duration_since(self.started),
                    );
                }
            }
            return;
        }
        record(self.name, self.started, ended);
        if let Some(key) = self.git_subcommand {
            add_keyed(
                "git_child_by_subcommand",
                key,
                ended.saturating_duration_since(self.started),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn materialization_breakdown_does_not_replay_a_lock_wait() {
        let recorder = Recorder::with_latency_attribution(true);
        let _installed = install(recorder.clone());
        let elapsed = Duration::from_millis(5);
        add("jj_git_lock_wait", elapsed);
        add_breakdown("jj_materialize_git_lock_wait", 5000);
        let totals = recorder.totals_micros();
        assert_eq!(totals["jj_materialize_git_lock_wait"], 5000);
        let data = recorder.0.lock().unwrap();
        assert_eq!(data.intervals.len(), 1);
        assert_eq!(data.latency_intervals.len(), 1);
    }

    #[test]
    fn latency_attribution_is_opt_in_and_counts_censored_spans() {
        let disabled = Recorder::with_latency_attribution(false);
        let started = Instant::now();
        {
            let _installed = install(disabled.clone());
            drop(span("lifecycle_lock_wait"));
        }
        assert!(
            disabled
                .attribution(started, Instant::now())
                .get("latency_attribution")
                .is_none()
        );

        let enabled = Recorder::with_latency_attribution(true);
        let _installed = install(enabled.clone());
        let started = Instant::now();
        let open = span("lifecycle_lock_wait");
        let now = Instant::now();
        let (snapshot, open_spans) = enabled
            .snapshot_closing_open_spans(now, Duration::ZERO)
            .expect("the recorder lock is free");
        assert_eq!(open_spans.len(), 1);
        let attributed = snapshot.attribution(started, now);
        let latency = &attributed["latency_attribution"];
        assert_eq!(latency["schema_version"], 1);
        assert_eq!(latency["span_count"], 1);
        assert_eq!(latency["censored_spans"], 1);
        assert_eq!(latency["pressure_evidence"]["host_memory"], "unknown");
        assert_eq!(
            latency["exclusive_wall_ms"]["lock_wait"]
                .as_u64()
                .unwrap_or(0)
                + latency["exclusive_wall_ms"]["unknown"]
                    .as_u64()
                    .unwrap_or(0),
            latency["elapsed_ms"]
        );
        drop(open);
    }

    #[test]
    fn spans_accumulate_across_threads_and_only_while_installed() {
        add("ignored", Duration::from_millis(5));
        let recorder = Recorder::default();
        {
            let _installed = install(recorder.clone());
            add("work", Duration::from_millis(3));
            drop(span("scoped"));
            let handed_on = active().unwrap();
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    let _installed = install(handed_on);
                    add("work", Duration::from_millis(4));
                });
            });
        }
        add("ignored", Duration::from_millis(5));
        let (millis, counts) = recorder.totals();
        assert_eq!(millis.get("work"), Some(&7));
        assert_eq!(counts.get("work"), Some(&2));
        assert_eq!(counts.get("scoped"), Some(&1));
        assert!(!counts.contains_key("ignored"));
    }

    #[test]
    fn attribution_partitions_parallel_children_and_nested_queue_time() {
        let recorder = Recorder::default();
        let _installed = install(recorder.clone());
        let start = Instant::now();
        let ms = |value| start + Duration::from_millis(value);
        record("subprocess_git", ms(1), ms(8));
        record("subprocess_other", ms(3), ms(9));
        record("process_spawn_lock_wait", ms(2), ms(4));
        record("repository_write_lock_wait", ms(8), ms(12));
        record("gate_verdict_wait", ms(0), ms(1));
        add("push_remote_tip_redecided", Duration::ZERO);
        let costs = recorder.attribution(start, ms(10));
        assert_eq!(costs["child_command_ms"], 5);
        assert_eq!(costs["queue_wait_ms"], 5);
        assert_eq!(costs["broker_and_unattributed_ms"], 0);
        assert_eq!(costs["retries"], 1);
    }

    #[test]
    fn a_wait_named_for_what_it_waits_on_is_queue_time() {
        for (name, queued) in [
            ("checkout_trash_catchup_lane_wait", true),
            ("main_graph_build_capacity_wait", true),
            ("push_git_lock_wait", true),
            ("jj_workspace_lock_bounded_wait", true),
            ("lifecycle_lock_promoted_wait", true),
            ("install_slot_wait", true),
            ("resource_acquisition", true),
            ("gate_owner_lock_wait", false),
            ("lifecycle_lock_held", false),
            ("artifact_worker_pacer_load_wait", false),
        ] {
            let recorder = Recorder::default();
            let _installed = install(recorder.clone());
            let start = Instant::now();
            let end = start + Duration::from_millis(10);
            record(name, start, end);
            let costs = recorder.attribution(start, end);
            let expected = if queued { (10, 0) } else { (0, 10) };
            assert_eq!(costs["queue_wait_ms"], expected.0, "{name}");
            assert_eq!(costs["broker_and_unattributed_ms"], expected.1, "{name}");
        }
    }

    #[test]
    fn distinct_counts_count_each_id_once_and_attach_no_id() {
        let recorder = Recorder::default();
        {
            let _installed = install(recorder.clone());
            for id in [4_711, 4_712, 4_711] {
                add_distinct("judged", id);
            }
        }
        add_distinct("judged", 4_713);
        assert_eq!(
            recorder.attachments()["phase_distinct_counts"],
            serde_json::json!({ "judged": 2 })
        );
        assert!(
            Recorder::default().attachments().is_empty(),
            "absent when nothing was counted"
        );
    }

    #[test]
    fn attachments_merge_by_name_and_only_while_installed() {
        attach("ignored", serde_json::json!(1));
        let recorder = Recorder::default();
        {
            let _installed = install(recorder.clone());
            attach(
                "lock",
                serde_json::json!({"queue_position": 3, "wait_ms": 7}),
            );
            attach(
                "lock",
                serde_json::json!({"queue_position": 0, "held_ms": 2}),
            );
            attach("scalar", serde_json::json!(1));
            attach("scalar", serde_json::json!(2));
        }
        let attachments = recorder.attachments();
        assert_eq!(
            attachments.get("lock"),
            Some(&serde_json::json!({"queue_position": 0, "wait_ms": 7, "held_ms": 2}))
        );
        assert_eq!(attachments.get("scalar"), Some(&serde_json::json!(2)));
        assert!(!attachments.contains_key("ignored"));
    }

    #[test]
    fn configured_values_are_counted_not_timed() {
        let recorder = Recorder::default();
        {
            let _installed = install(recorder.clone());
            value("budget", Duration::from_secs(3_600));
            value("budget", Duration::from_secs(60));
        }
        let (millis, counts) = recorder.totals();
        assert_eq!(millis.get("budget"), Some(&0));
        assert_eq!(counts.get("budget"), Some(&2));
        assert_eq!(
            recorder.attachments().get("phase_values_ms"),
            Some(&serde_json::json!({"budget": 3_600_000}))
        );
    }

    #[test]
    fn keyed_occurrences_accumulate_count_total_and_max() {
        let recorder = Recorder::default();
        {
            let _installed = install(recorder.clone());
            add_keyed("holders", "retire strip.rs:10", Duration::from_secs(6));
            add_keyed("holders", "retire strip.rs:10", Duration::from_secs(9));
            add_keyed("holders", "gc gc.rs:20", Duration::from_secs(5));
        }
        assert_eq!(
            recorder.attachments().get("holders"),
            Some(&serde_json::json!({
                "retire strip.rs:10": {"count": 2, "total_ms": 15_000, "max_ms": 9_000},
                "gc gc.rs:20": {"count": 1, "total_ms": 5_000, "max_ms": 5_000},
            }))
        );
    }

    #[test]
    fn interrupted_snapshots_close_open_spans_without_touching_the_recorder() {
        let recorder = Recorder::default();
        let _installed = install(recorder.clone());
        add("finished", Duration::from_millis(2));
        let outer = span("outer");
        std::thread::sleep(Duration::from_millis(3));
        let inner = span("subprocess_git");
        std::thread::sleep(Duration::from_millis(3));
        let started = outer.started;
        let now = Instant::now();
        let (snapshot, open) = recorder
            .snapshot_closing_open_spans(now, Duration::from_millis(100))
            .expect("the lock is free");
        let names: Vec<_> = open.iter().map(|span| span.name).collect();
        assert_eq!(names, ["outer", "subprocess_git"], "outermost first");
        assert!(open[0].elapsed >= open[1].elapsed);
        assert!(open[1].elapsed >= Duration::from_millis(3));
        let (millis, counts) = snapshot.totals();
        assert!(millis["outer"] >= 6, "{millis:?}");
        assert_eq!(counts["finished"], 1);
        assert_eq!(counts["subprocess_git"], 1);
        assert!(snapshot.attribution(started, now)["child_command_ms"].as_u64() >= Some(3));
        assert_eq!(
            recorder.open_spans(now).len(),
            2,
            "still open in the original"
        );
        assert!(
            !recorder.totals().1.contains_key("outer"),
            "not closed in the original"
        );
        drop(inner);
        drop(outer);
        assert!(recorder.open_spans(Instant::now()).is_empty());
        assert_eq!(recorder.totals().1["outer"], 1);
    }

    #[test]
    fn spans_opened_without_a_recorder_are_not_tracked() {
        let outer = span("unrecorded");
        let recorder = Recorder::default();
        let _installed = install(recorder.clone());
        drop(outer);
        assert!(recorder.open_spans(Instant::now()).is_empty());
    }

    #[test]
    fn git_children_are_told_apart_from_other_children() {
        let recorder = Recorder::default();
        let _installed = install(recorder.clone());
        drop(subprocess_span(&std::process::Command::new(
            "/opt/homebrew/bin/git",
        )));
        drop(subprocess_span(&std::process::Command::new("gh")));
        let (_, counts) = recorder.totals();
        assert_eq!(counts.get("subprocess_git"), Some(&1));
        assert_eq!(counts.get("subprocess_other"), Some(&1));
    }

    #[test]
    fn git_children_are_broken_down_by_subcommand() {
        let recorder = Recorder::default();
        let _installed = install(recorder.clone());
        for args in [
            vec!["-C", "/some/path", "status", "--porcelain"],
            vec!["status"],
            vec!["stash", "list"],
            vec![
                "-c",
                "name=secret",
                "switch",
                "-c",
                "secret-branch",
                "secret-rev",
            ],
            vec!["frobnicate", "/secret/path"],
        ] {
            let mut command = std::process::Command::new("git");
            command.args(args);
            drop(subprocess_span(&command));
        }
        let by = recorder.0.lock().unwrap().attachments["git_child_by_subcommand"].clone();
        assert_eq!(by["status"]["count"], 2);
        assert_eq!(by["stash_list"]["count"], 1);
        assert_eq!(by["switch"]["count"], 1);
        assert_eq!(by["other"]["count"], 1);
        assert!(!by.to_string().contains("secret"));
    }
}
