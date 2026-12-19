use super::super::{Bucket, attribute};

use super::support::interval;

const NANOS_PER_MILLISECOND: u64 = 1_000_000;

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
fn status_operation_spans_keep_nested_git_and_unobserved_time_distinct() {
    for operation in [
        "command_arguments_parse",
        "command_output_exit_code",
        "command_interruption_monitor_stop",
        "command_setup_sweep_priority",
        "command_setup_process_label",
        "command_setup_interruption_monitor",
        "status_preflight_validation",
        "status_phase_timing_snapshot",
        "status_broker_open",
        "status_brief_build",
        "status_routine_context",
        "status_compact_projection",
        "status_write_lock_snapshot",
        "status_compact_render",
        "status_revision_render",
        "status_repository_stack_view",
        "status_branch_cleanup_advice",
        "status_compact_projection_release",
        "status_write_lock_release",
        "status_broker_release",
        "status_metric_detail_record",
        "status_phase_timing_release",
    ] {
        assert_eq!(Bucket::for_operation(operation), Bucket::BrokerService);
    }

    let spans = [
        interval(
            0,
            80,
            Bucket::for_operation("status_broker_open"),
            1,
            1,
            None,
            "status_broker_open",
        ),
        interval(
            30,
            60,
            Bucket::for_operation("git_program_resolve"),
            1,
            2,
            Some(1),
            "git_program_resolve",
        ),
    ];
    let report = attribute(100 * NANOS_PER_MILLISECOND, &spans, 2, 0, 0, 0);
    assert_eq!(report.exclusive_wall_ms["broker_service"], 50);
    assert_eq!(report.exclusive_wall_ms["git"], 30);
    assert_eq!(report.exclusive_wall_ms["unknown"], 20);
    assert_eq!(report.exclusive_wall_ms.values().sum::<u64>(), 100);
    assert_eq!(report.unknown_fraction_ppm, Some(200_000));
}
