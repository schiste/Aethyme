//! Opt-in, bounded critical-path attribution for local command telemetry.
//!
//! Intervals use monotonic offsets and operation labels from a fixed set of
//! source call sites. They never contain repository paths, arguments, or
//! identities. The caller records them only with `AETHYME_KNOWLEDGE_M0=1`.

use std::collections::BTreeMap;

pub(crate) const MAX_RECORDED_SPANS: usize = 512;
pub(crate) const MAX_CRITICAL_PATH_INTERVALS: usize = 64;
const NANOS_PER_MILLISECOND: u64 = 1_000_000;

pub(crate) fn enabled() -> bool {
    std::env::var("AETHYME_KNOWLEDGE_M0").is_ok_and(|value| value == "1")
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Bucket {
    BrokerService,
    ChildProcessWait,
    Git,
    NetworkProviderWait,
    RepositorySetup,
    RepositoryDependency,
    HookExecution,
    RepositoryTest,
    CiQueueWait,
    CiExecution,
    LockWait,
    CapacityWait,
}

impl Bucket {
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::BrokerService => "broker_service",
            Self::ChildProcessWait => "child_process_wait",
            Self::Git => "git",
            Self::NetworkProviderWait => "network_provider_wait",
            Self::RepositorySetup => "repository_setup",
            Self::RepositoryDependency => "repository_dependency",
            Self::HookExecution => "hook_execution",
            Self::RepositoryTest => "repository_test",
            Self::CiQueueWait => "ci_queue_wait",
            Self::CiExecution => "ci_execution",
            Self::LockWait => "lock_wait",
            Self::CapacityWait => "capacity_wait",
        }
    }

    const fn priority(self) -> u8 {
        match self {
            Self::LockWait | Self::CapacityWait => 100,
            Self::CiQueueWait | Self::CiExecution | Self::NetworkProviderWait => 90,
            Self::Git
            | Self::ChildProcessWait
            | Self::RepositoryDependency
            | Self::HookExecution
            | Self::RepositoryTest => 80,
            Self::RepositorySetup => 70,
            Self::BrokerService => 10,
        }
    }

    pub(crate) fn for_operation(name: &'static str) -> Self {
        match name {
            "lifecycle_lock_wait"
            | "lifecycle_lock_promoted_wait"
            | "process_spawn_lock_wait"
            | "repository_write_lock_wait"
            | "operation_outcome_record_wait"
            | "gate_owner_lock_wait"
            | "broker_db_busy_wait" => Self::LockWait,
            "install_slot_wait"
            | "shared_cache_wait_exhausted"
            | "shared_cache_waited_for_fill"
            | "gate_admission_wait_outside_slot"
            | "gate_verdict_wait"
            | "gate_slot_reacquire"
            | "main_graph_build_capacity_wait" => Self::CapacityWait,
            "subprocess_git" => Self::Git,
            "subprocess_other" | "review_on_push_child_wait" => Self::ChildProcessWait,
            "ci_queue_wait" | "remote_ci_queue_wait" => Self::CiQueueWait,
            "ci_execution" | "remote_ci_execution" => Self::CiExecution,
            _ if name.starts_with("hook_") || name.starts_with("agent_hook") => Self::HookExecution,
            _ if name.starts_with("git_worktree_")
                || name.starts_with("worktree_")
                || name.starts_with("checkout_")
                || name.starts_with("session_start_checkout")
                || name.starts_with("submit_batch_checkout") =>
            {
                Self::RepositorySetup
            }
            _ if name.starts_with("prepare_")
                || name.starts_with("preparation_")
                || name.contains("dependency") =>
            {
                Self::RepositoryDependency
            }
            _ if name.starts_with("test_")
                || name.contains("_test_")
                || name.contains("vitest") =>
            {
                Self::RepositoryTest
            }
            _ if name.starts_with("git_") => Self::Git,
            _ if name.contains("provider")
                || name.contains("_remote_")
                || matches!(name, "default_branch_fetch" | "push_pr_lookup") =>
            {
                Self::NetworkProviderWait
            }
            _ => Self::BrokerService,
        }
    }
}

/// Assign a bounded category to a child process from its executable and
/// known command verb. Arguments are inspected but never retained.
pub(crate) fn child_process_bucket(
    program: &str,
    git_subcommand: Option<&str>,
    args: &[String],
) -> Bucket {
    let executable = program.rsplit('/').next().unwrap_or(program);
    if executable == "git" {
        return match git_subcommand.unwrap_or("") {
            "clone" | "fetch" | "pull" | "push" | "ls_remote" => Bucket::NetworkProviderWait,
            "worktree" | "checkout" | "switch" => Bucket::RepositorySetup,
            _ => Bucket::Git,
        };
    }
    if executable == "gh" || executable == "glab" {
        // A provider CLI reports remote calls; `gh run watch` combines queue
        // and execution time, so do not infer those two sub-buckets.
        return Bucket::NetworkProviderWait;
    }

    let verb = args.first().map(String::as_str).unwrap_or("");
    match (executable, verb) {
        ("cargo", "test" | "nextest")
        | ("pnpm", "test")
        | ("npm", "test")
        | ("yarn", "test")
        | ("pytest", _)
        | ("vitest", _)
        | ("jest", _) => Bucket::RepositoryTest,
        ("cargo", "build" | "check" | "fetch" | "install")
        | ("pnpm", "install" | "fetch")
        | ("npm", "install" | "ci")
        | ("yarn", "install")
        | ("uv", "sync" | "pip")
        | ("pip", "install") => Bucket::RepositoryDependency,
        ("pre-commit", _) | ("lefthook", _) | ("husky", _) => Bucket::HookExecution,
        _ => Bucket::ChildProcessWait,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Interval {
    pub(crate) start_ns: u64,
    pub(crate) end_ns: u64,
    pub(crate) bucket: Bucket,
    pub(crate) thread_id: u64,
    pub(crate) span_id: u64,
    pub(crate) parent_span_id: Option<u64>,
    pub(crate) operation: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PathInterval {
    pub(crate) bucket: Option<Bucket>,
    pub(crate) operation: Option<&'static str>,
    pub(crate) span_id: Option<u64>,
    pub(crate) parent_span_id: Option<u64>,
    pub(crate) start_ns: u64,
    pub(crate) end_ns: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Report {
    pub(crate) elapsed_ms: u64,
    pub(crate) exclusive_wall_ms: BTreeMap<&'static str, u64>,
    pub(crate) parallel_work_ms: u64,
    pub(crate) critical_path_intervals: Vec<PathInterval>,
    pub(crate) critical_path_intervals_truncated: bool,
    pub(crate) span_count: u64,
    pub(crate) censored_spans: u64,
    pub(crate) dropped_spans: u64,
    pub(crate) unknown_fraction_ppm: Option<u64>,
    pub(crate) retries: u64,
}

#[derive(Clone, Copy)]
struct Event {
    at: u64,
    interval: usize,
    opening: bool,
}

/// Partition the command's monotonic wall interval by the most specific
/// observed span. A gap or a capped recorder is unknown; overlapping work on
/// distinct threads is reported separately and never added to wall buckets.
pub(crate) fn attribute(
    elapsed_ns: u64,
    intervals: &[Interval],
    span_count: u64,
    censored_spans: u64,
    dropped_spans: u64,
    retries: u64,
) -> Report {
    let elapsed_ms = elapsed_ns / NANOS_PER_MILLISECOND;
    let mut bounded = Vec::with_capacity(intervals.len());
    for interval in intervals {
        let start_ns = interval.start_ns.min(elapsed_ns);
        let end_ns = interval.end_ns.min(elapsed_ns);
        if start_ns < end_ns {
            bounded.push(Interval {
                start_ns,
                end_ns,
                ..*interval
            });
        }
    }

    let mut events = Vec::with_capacity(bounded.len().saturating_mul(2));
    for (index, interval) in bounded.iter().enumerate() {
        events.push(Event {
            at: interval.start_ns,
            interval: index,
            opening: true,
        });
        events.push(Event {
            at: interval.end_ns,
            interval: index,
            opening: false,
        });
    }
    events.sort_by_key(|event| (event.at, event.opening, event.interval));

    let mut active = Vec::<usize>::new();
    let mut exclusive_ns = BTreeMap::<&'static str, u64>::new();
    let mut parallel_work_ns = 0u64;
    let mut path = Vec::<PathInterval>::new();
    let mut cursor = 0usize;
    let mut previous = 0u64;

    while cursor < events.len() {
        let at = events[cursor].at;
        if previous < at {
            account_segment(
                previous,
                at,
                &active,
                &bounded,
                &mut exclusive_ns,
                &mut parallel_work_ns,
                &mut path,
            );
        }
        while cursor < events.len() && events[cursor].at == at {
            let event = events[cursor];
            if event.opening {
                active.push(event.interval);
            } else {
                active.retain(|index| *index != event.interval);
            }
            cursor += 1;
        }
        previous = at;
    }
    if previous < elapsed_ns {
        account_segment(
            previous,
            elapsed_ns,
            &active,
            &bounded,
            &mut exclusive_ns,
            &mut parallel_work_ns,
            &mut path,
        );
    }

    let mut exclusive_wall_ms = BTreeMap::new();
    if dropped_spans == 0 {
        let mut known_ms = 0u64;
        for (bucket, nanos) in exclusive_ns {
            let millis = nanos / NANOS_PER_MILLISECOND;
            known_ms = known_ms.saturating_add(millis);
            exclusive_wall_ms.insert(bucket, millis);
        }
        // The remainder includes uninstrumented time and millisecond rounding
        // loss, and makes the wall partition reconcile exactly.
        exclusive_wall_ms.insert("unknown", elapsed_ms.saturating_sub(known_ms));
    } else {
        // When the recorder cap is reached, operation-level coverage is no
        // longer representative. Preserve the observed interval sample but
        // do not claim a partial partition is complete.
        exclusive_wall_ms.insert("unknown", elapsed_ms);
    }

    let parallel_work_ms = parallel_work_ns / NANOS_PER_MILLISECOND;
    let unknown_ms = exclusive_wall_ms
        .get("unknown")
        .copied()
        .unwrap_or(elapsed_ms);
    let unknown_fraction_ppm = (elapsed_ms > 0)
        .then(|| ((unknown_ms as u128 * 1_000_000) / elapsed_ms as u128).min(1_000_000) as u64);
    let critical_path_intervals_truncated = path.len() > MAX_CRITICAL_PATH_INTERVALS;
    path.truncate(MAX_CRITICAL_PATH_INTERVALS);

    Report {
        elapsed_ms,
        exclusive_wall_ms,
        parallel_work_ms,
        critical_path_intervals: path,
        critical_path_intervals_truncated,
        span_count,
        censored_spans,
        dropped_spans,
        unknown_fraction_ppm,
        retries,
    }
}

fn account_segment(
    start_ns: u64,
    end_ns: u64,
    active: &[usize],
    intervals: &[Interval],
    exclusive_ns: &mut BTreeMap<&'static str, u64>,
    parallel_work_ns: &mut u64,
    path: &mut Vec<PathInterval>,
) {
    let elapsed = end_ns.saturating_sub(start_ns);
    if elapsed == 0 {
        return;
    }
    let selected = active.iter().copied().max_by_key(|index| {
        let interval = intervals[*index];
        (
            interval.bucket.priority(),
            interval.start_ns,
            interval.span_id,
        )
    });
    let bucket = selected.map(|index| intervals[index].bucket);
    if let Some(bucket) = bucket {
        let value = exclusive_ns.entry(bucket.key()).or_default();
        *value = value.saturating_add(elapsed);
    }

    let mut threads: Vec<u64> = active
        .iter()
        .map(|index| intervals[*index].thread_id)
        .collect();
    threads.sort_unstable();
    threads.dedup();
    if threads.len() > 1 {
        *parallel_work_ns =
            parallel_work_ns.saturating_add(elapsed.saturating_mul((threads.len() - 1) as u64));
    }

    let (operation, span_id, parent_span_id) = selected.map_or((None, None, None), |index| {
        let interval = intervals[index];
        (
            Some(interval.operation),
            Some(interval.span_id),
            interval.parent_span_id,
        )
    });
    let next = PathInterval {
        bucket,
        operation,
        span_id,
        parent_span_id,
        start_ns,
        end_ns,
    };
    if let Some(last) = path.last_mut()
        && last.bucket == next.bucket
        && last.operation == next.operation
        && last.span_id == next.span_id
        && last.parent_span_id == next.parent_span_id
        && last.end_ns == next.start_ns
    {
        last.end_ns = next.end_ns;
    } else {
        path.push(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn interval(
        start_ms: u64,
        end_ms: u64,
        bucket: Bucket,
        thread_id: u64,
        span_id: u64,
        parent_span_id: Option<u64>,
        operation: &'static str,
    ) -> Interval {
        Interval {
            start_ns: start_ms * NANOS_PER_MILLISECOND,
            end_ns: end_ms * NANOS_PER_MILLISECOND,
            bucket,
            thread_id,
            span_id,
            parent_span_id,
            operation,
        }
    }

    #[test]
    fn nested_and_parallel_spans_reconcile_with_unknown_time() {
        let spans = [
            interval(0, 18, Bucket::BrokerService, 1, 1, None, "command"),
            interval(2, 12, Bucket::Git, 1, 2, Some(1), "subprocess_git"),
            interval(5, 8, Bucket::LockWait, 1, 3, Some(2), "lifecycle_lock_wait"),
            interval(8, 15, Bucket::ChildProcessWait, 2, 4, Some(1), "child"),
        ];
        let report = attribute(20 * NANOS_PER_MILLISECOND, &spans, 4, 1, 0, 2);
        assert_eq!(report.exclusive_wall_ms["broker_service"], 5);
        assert_eq!(report.exclusive_wall_ms["git"], 3);
        assert_eq!(report.exclusive_wall_ms["lock_wait"], 3);
        assert_eq!(report.exclusive_wall_ms["child_process_wait"], 7);
        assert_eq!(report.exclusive_wall_ms["unknown"], 2);
        assert_eq!(report.exclusive_wall_ms.values().sum::<u64>(), 20);
        assert_eq!(report.parallel_work_ms, 7);
        assert_eq!(report.censored_spans, 1);
        assert_eq!(report.retries, 2);
        assert_eq!(report.unknown_fraction_ppm, Some(100_000));
        assert_eq!(report.critical_path_intervals.len(), 6);
        assert_eq!(report.critical_path_intervals[1].parent_span_id, Some(1));
    }

    #[test]
    fn waits_and_provider_time_do_not_inflate_broker_service() {
        let spans = [
            interval(0, 100, Bucket::BrokerService, 1, 1, None, "command"),
            interval(
                20,
                80,
                Bucket::NetworkProviderWait,
                1,
                2,
                Some(1),
                "push_pr_lookup",
            ),
            interval(
                35,
                50,
                Bucket::CapacityWait,
                1,
                3,
                Some(2),
                "install_slot_wait",
            ),
        ];
        let report = attribute(100 * NANOS_PER_MILLISECOND, &spans, 3, 0, 0, 0);
        assert_eq!(report.exclusive_wall_ms["broker_service"], 40);
        assert_eq!(report.exclusive_wall_ms["network_provider_wait"], 45);
        assert_eq!(report.exclusive_wall_ms["capacity_wait"], 15);
        assert_eq!(report.exclusive_wall_ms["unknown"], 0);
        assert_eq!(report.exclusive_wall_ms.values().sum::<u64>(), 100);
    }

    #[test]
    fn censored_intervals_are_clamped_and_missing_work_stays_unknown() {
        let spans = [interval(
            10,
            110,
            Bucket::RepositoryTest,
            7,
            9,
            Some(3),
            "repository_test",
        )];
        let report = attribute(70 * NANOS_PER_MILLISECOND, &spans, 1, 1, 0, 0);
        assert_eq!(report.exclusive_wall_ms["repository_test"], 60);
        assert_eq!(report.exclusive_wall_ms["unknown"], 10);
        let test_interval = report
            .critical_path_intervals
            .iter()
            .find(|interval| interval.bucket == Some(Bucket::RepositoryTest))
            .unwrap();
        assert_eq!(test_interval.start_ns, 10 * NANOS_PER_MILLISECOND);
        assert_eq!(test_interval.end_ns, 70 * NANOS_PER_MILLISECOND);

        let no_spans = attribute(5 * NANOS_PER_MILLISECOND, &[], 0, 0, 0, 0);
        assert_eq!(no_spans.exclusive_wall_ms["unknown"], 5);
        assert_eq!(no_spans.unknown_fraction_ppm, Some(1_000_000));
    }

    #[test]
    fn dropped_intervals_make_the_whole_partition_unknown() {
        let spans = [interval(0, 8, Bucket::Git, 1, 1, None, "subprocess_git")];
        let report = attribute(10 * NANOS_PER_MILLISECOND, &spans, 513, 0, 1, 0);
        assert_eq!(report.exclusive_wall_ms, BTreeMap::from([("unknown", 10)]));
        assert_eq!(report.dropped_spans, 1);
        assert_eq!(report.unknown_fraction_ppm, Some(1_000_000));
    }

    #[test]
    fn child_process_labels_use_only_known_verbs() {
        assert_eq!(
            child_process_bucket("/usr/bin/git", Some("fetch"), &[]),
            Bucket::NetworkProviderWait
        );
        assert_eq!(
            child_process_bucket("gh", None, &["run".into(), "watch".into()]),
            Bucket::NetworkProviderWait
        );
        assert_eq!(
            child_process_bucket("cargo", None, &["test".into()]),
            Bucket::RepositoryTest
        );
        assert_eq!(
            child_process_bucket("cargo", None, &["build".into()]),
            Bucket::RepositoryDependency
        );
        assert_eq!(
            child_process_bucket("poller", None, &["/secret/path".into()]),
            Bucket::ChildProcessWait
        );
    }
}
