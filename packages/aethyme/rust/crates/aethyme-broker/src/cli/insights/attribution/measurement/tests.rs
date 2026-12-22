use super::*;
use crate::insights::{PullRequestObservation, SessionInsightRow};
use serde_json::json;

#[test]
fn concurrent_sessions_censor_missing_milestones_and_reconcile_shared_turns() {
    let row = |id, signals, closed_at| SessionInsightRow {
        session_id: id,
        origin: crate::SessionOrigin::Spawned,
        created_at: 10,
        closed_at,
        in_flight: false,
        active_ms: (signals > 1).then_some(20),
        signals,
    };
    let mut input = InsightsInput {
        sessions: vec![row(1, 2, Some(60)), row(2, 1, None), row(3, 0, None)],
        pull_requests: vec![PullRequestObservation {
            repository: "fixture".into(),
            pr_number: 1,
            session_ids: vec![2],
            opened_at: Some(20),
            merged_at: None,
        }],
        ..Default::default()
    };
    input.stage_times = crate::insights::stage_map(&Default::default(), &input.pull_requests);
    input
        .stage_times
        .insert(1, BTreeMap::from([(Stage::Landed, 50)]));
    let event = |id, ts, attempt: &str| {
        let payload = json!({"turn_id":attempt,"prompt":"private","usage":{"input_tokens":3,"cached_tokens":1,"estimated_micro_usd":12}});
        let receipt =
            serde_json::to_string(&turn::Turn::extract(&payload, Some("revision"))).unwrap();
        assert!(!receipt.contains("private") && !receipt.contains(attempt));
        Event {
            id: ts,
            schema_version: 1,
            ts,
            kind: turn::EVENT.into(),
            session_id: Some(id),
            payload_json: Some(receipt),
        }
    };
    let events = [
        event(1, 25, "shared"),
        event(2, 30, "shared"),
        event(1, 61, "late"),
        event(2, 100, "future"),
    ];
    let report = Measurement::collect(
        &input,
        &events,
        &TaskWindows::new(&input, &events),
        Window {
            from_ms: 10,
            until_ms: 100,
        },
    );
    assert_eq!(report.signal_only, 1);
    assert_eq!(report.missing_signals, 1);
    assert_eq!(report.censored, 2);
    assert_eq!(report.time_to_land_ms.mean_ms, Some(40));
    assert_eq!(report.stages["pr_merged"], 0);
    assert_eq!(report.duplicate_receipts, 1);
    assert_eq!(report.join_failures, 1);
    assert_eq!(report.attributed.input_tokens.total, Some(3));
    assert_eq!(report.attributed.cached_tokens.total, Some(1));
    assert_eq!(report.attributed.observed_micro_usd.total, None);
    assert_eq!(report.attributed.estimated_micro_usd.total, Some(12));
    assert_eq!(report.unallocated_share, Some(0.5));
}

#[test]
fn terminal_evidence_does_not_promote_unknown_outcomes() {
    for (outcome, reason, delivery, class) in [
        ("succeeded", "", "", "confirmed_success"),
        ("succeeded", "", "output_error", "lost_response"),
        ("outcome_unknown", "", "", "unknown"),
        ("refused", "", "", "tool_refusal"),
        ("environment_failure", "", "", "environment_failure"),
        ("environment_failure", "git_timed_out", "", "timeout"),
        ("failed", "git_git", "", "failed_child"),
    ] {
        let record = Record {
            ts: 10,
            session_id: None,
            duration_ms: 2,
            output_bytes: 0,
            outcome: outcome.into(),
            outcome_reason: Some(reason.into()),
            hook_delivery: Some(delivery.into()),
            attribution: Attribution {
                child_command_ms: 1,
                queue_wait_ms: 0,
                broker_and_unattributed_ms: 1,
                retries: 0,
            },
        };
        assert_eq!(record.terminal(), class);
    }
}
