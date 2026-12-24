//! Per-release scoreboard over `command-metrics.jsonl`.
//!
//! Impact is measured by deploying a release and reading what it recorded, so
//! the rows are grouped by the `aethyme_version` that wrote them. Rows from
//! before that field existed fall under [`UNVERSIONED`]. Everything here is a
//! pure fold over lines: no clock, no repository, no broker state.

pub(crate) use fold::summarize_rows;
use std::collections::BTreeMap;

mod delivery;
mod failures;
mod fold;
mod releases;

pub use failures::exit_class;
pub use failures::failure_reasons;
pub use failures::failure_shape;
pub use releases::by_release;
use releases::percentile;
use releases::release_json;
pub(crate) use releases::summarize;

/// The group for rows written before rows named their release.
pub const UNVERSIONED: &str = "unversioned";

#[derive(Default)]
struct CommandTotals {
    durations_ms: Vec<u64>,
    exit_classes: BTreeMap<&'static str, u64>,
    phase_ms: BTreeMap<String, u64>,
}

#[derive(Default)]
struct ReleaseTotals {
    sessions: delivery::Sessions,
    first_ts: Option<i64>,
    last_ts: Option<i64>,
    commands: BTreeMap<String, CommandTotals>,
}

/// The `failure_class` recorded when a guarded `exec` ran and the wrapped
/// command itself exited non-zero while the guard found nothing wrong. That
/// is the wrapped command's own result (a failing test, a linter finding), not
/// a broker failure.
pub const WRAPPED_COMMAND_FAILED: &str = "wrapped_command_failed";

/// The `outcome_reason` of a metrics row whose wrapped command was ended by a
/// signal rather than by its own exit.
pub const WRAPPED_COMMAND_SIGNALLED: &str = "wrapped_command_signalled";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_grouped_by_the_release_that_wrote_them() {
        let log = [
            r#"{"ts":10,"command":"submit","duration_ms":900,"exit":0}"#,
            r#"{"ts":20,"aethyme_version":"0.8.70","command":"submit","duration_ms":100,"exit":0,"phase_timings_ms":{"ownership":70,"planning":20}}"#,
            r#"{"ts":30,"aethyme_version":"0.8.70","command":"submit","duration_ms":300,"exit":3,"phase_timings_ms":{"ownership":10}}"#,
            r#"{"ts":40,"aethyme_version":"0.8.70","command":"exec","duration_ms":50,"exit":6}"#,
            "torn line",
            r#"{"ts":50,"aethyme_version":"0.8.71","command":"submit","duration_ms":5,"exit":1}"#,
        ];
        let board = by_release(log.into_iter());
        let versions: Vec<&str> = board
            .as_array()
            .unwrap()
            .iter()
            .map(|release| release["aethyme_version"].as_str().unwrap())
            .collect();
        assert_eq!(versions, [UNVERSIONED, "0.8.70", "0.8.71"]);

        let release = &board[1];
        assert_eq!(release["calls"], 3);
        assert_eq!(release["total_ms"], 450);
        assert_eq!(release["not_ok"], 2);
        assert_eq!(release["first_ts"], 20);
        assert_eq!(release["last_ts"], 40);
        let submit = &release["commands"][1];
        assert_eq!(submit["command"], "submit");
        assert_eq!(submit["p50_ms"], 100);
        assert_eq!(submit["p95_ms"], 300);
        assert_eq!(submit["exit_classes"]["ok"], 1);
        assert_eq!(submit["exit_classes"]["refused"], 1);
        assert_eq!(submit["top_phases_ms"][0]["phase"], "ownership");
        assert_eq!(submit["top_phases_ms"][0]["total_ms"], 80);
        assert_eq!(release["commands"][0]["exit_classes"]["host"], 1);
        assert_eq!(board[2]["commands"][0]["exit_classes"]["unclassified"], 1);
    }

    #[test]
    fn percentiles_use_the_nearest_rank() {
        assert_eq!(percentile(&[], 50), 0);
        assert_eq!(percentile(&[7], 95), 7);
        assert_eq!(percentile(&[1, 2, 3, 4], 50), 2);
        assert_eq!(percentile(&[1, 2, 3, 4], 95), 4);
    }

    #[test]
    fn every_assigned_exit_code_has_a_class() {
        assert_eq!(exit_class(0), "ok");
        assert_eq!(exit_class(1), "unclassified");
        assert_eq!(exit_class(2), "usage");
        assert_eq!(exit_class(3), "refused");
        assert_eq!(exit_class(4), "verification_failed");
        assert_eq!(exit_class(5), "outcome_unknown");
        assert_eq!(exit_class(6), "host");
        assert_eq!(exit_class(12), "lease_wait");
        assert_eq!(exit_class(137), "unclassified");
    }

    #[test]
    fn the_same_failure_in_two_sessions_is_one_reason() {
        assert_eq!(
            failure_shape(
                "host resource bundle unavailable: preparation_cache: exclusive key is held by lease e4fb2dea09e7e1b5c (holder 4412)\nsecond line"
            ),
            "host resource bundle unavailable: preparation_cache: exclusive key is held by lease <id> (holder N)"
        );
        assert_eq!(
            failure_shape("session 6242 is already closed; see /Users/someone/repo/.aethyme/x.md."),
            "session N is already closed; see <path>."
        );
        assert_eq!(
            failure_shape("step \"js-deps\" failed with exit Some(2)"),
            "step \"js-deps\" failed with exit Some(N)"
        );
        assert_eq!(failure_shape(&"word ".repeat(100)).chars().count(), 160);
    }

    #[test]
    fn failure_reasons_rank_commands_and_reasons_and_count_the_remainder() {
        let mut failures = vec![
            (
                "broker.prepare",
                1,
                "cache is held by lease aaaaaaaaaaaaaaaa",
            ),
            (
                "broker.prepare",
                1,
                "cache is held by lease bbbbbbbbbbbbbbbb",
            ),
            ("broker.prepare", 3, "session 7 is already closed"),
            ("broker.push", 5, "outcome unknown"),
        ];
        let distinct: Vec<String> = (0..6)
            .map(|n| format!("reason {}", "x".repeat(n + 1)))
            .collect();
        failures.extend(
            distinct
                .iter()
                .map(|reason| ("broker.sync", 1, reason.as_str())),
        );
        let report = failure_reasons(
            failures
                .into_iter()
                .map(|(command, exit, message)| (command, exit, message, None)),
        );
        let commands: Vec<_> = report
            .as_array()
            .unwrap()
            .iter()
            .map(|command| {
                (
                    command["command"].as_str().unwrap(),
                    command["failures"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            commands,
            [
                ("broker.sync", 6),
                ("broker.prepare", 3),
                ("broker.push", 1)
            ]
        );
        let prepare = &report[1]["reasons"];
        assert_eq!(prepare[0]["reason"], "cache is held by lease <id>");
        assert_eq!(prepare[0]["count"], 2);
        assert_eq!(prepare[0]["exit_class"], "unclassified");
        assert_eq!(prepare[1]["exit_class"], "refused");
        assert_eq!(report[0]["reasons"].as_array().unwrap().len(), 5);
        assert_eq!(report[0]["other_failures"], 1);
        assert_eq!(report[2]["reasons"][0]["exit_class"], "outcome_unknown");
    }

    #[test]
    fn wrapped_command_failures_are_counted_apart_from_broker_failures() {
        let failures = vec![
            (
                "broker.exec",
                1,
                "the command exited 101",
                Some(WRAPPED_COMMAND_FAILED),
            ),
            (
                "broker.exec",
                1,
                "the command exited 1",
                Some(WRAPPED_COMMAND_FAILED),
            ),
            (
                "broker.exec",
                1,
                "the command exited 2",
                Some(WRAPPED_COMMAND_FAILED),
            ),
            (
                "broker.exec",
                3,
                "session 7 is already closed",
                Some("command_failed"),
            ),
            ("broker.push", 5, "outcome unknown", None),
        ];
        let report = failure_reasons(failures.into_iter());
        let exec = &report[0];
        assert_eq!(exec["command"], "broker.exec");
        assert_eq!(exec["failures"], 1);
        assert_eq!(exec["wrapped_command_failures"], 3);
        assert_eq!(exec["other_failures"], 0);
        let reasons = exec["reasons"].as_array().unwrap();
        assert_eq!(reasons.len(), 1);
        assert_eq!(reasons[0]["reason"], "session N is already closed");
        assert_eq!(reasons[0]["exit_class"], "refused");
        assert_eq!(report[1]["command"], "broker.push");
        assert_eq!(report[1]["wrapped_command_failures"], 0);
    }

    #[test]
    fn a_command_with_only_wrapped_failures_has_no_broker_failures_or_reasons() {
        let failures = vec![
            (
                "broker.exec",
                1,
                "the command exited 1",
                Some(WRAPPED_COMMAND_FAILED),
            ),
            (
                "broker.exec",
                1,
                "the command exited 1",
                Some(WRAPPED_COMMAND_FAILED),
            ),
        ];
        let report = failure_reasons(failures.into_iter());
        assert_eq!(report.as_array().unwrap().len(), 1);
        assert_eq!(report[0]["failures"], 0);
        assert_eq!(report[0]["wrapped_command_failures"], 2);
        assert!(report[0]["reasons"].as_array().unwrap().is_empty());
        assert_eq!(report[0]["other_failures"], 0);
    }
}
