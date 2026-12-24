use std::path::Path;

use super::super::{PreparationRecord, PreparationState, PreparationStepTiming, write_record};
use super::known_short;

fn record(
    root: &Path,
    session_id: i64,
    digest: &str,
    state: PreparationState,
    completed_at: Option<i64>,
    step_ms: &[u64],
) {
    let record = PreparationRecord {
        schema_version: super::super::PREPARATION_SCHEMA_VERSION,
        session_id,
        state,
        digest: digest.into(),
        source_digest: "source".into(),
        started_at: 1,
        completed_at,
        failed_step: None,
        exit_code: None,
        host_lease_id: None,
        host_lease_generation: None,
        package_store: None,
        runtimes: Vec::new(),
        steps: step_ms
            .iter()
            .map(|duration_ms| PreparationStepTiming {
                duration_ms: *duration_ms,
                outcome: "ok".into(),
                ..PreparationStepTiming::default()
            })
            .collect(),
    };
    let path = root.join(format!(
        ".aethyme/run/preparation/session-{session_id}.json"
    ));
    write_record(&path, &record).unwrap();
}

#[test]
fn only_a_short_success_of_the_same_inputs_is_known_short() {
    use PreparationState::{Current, Failed, InProgress};
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    assert!(!known_short(root, "a"), "no history");

    record(root, 1, "a", Current, Some(10), &[5_000, 4_000]);
    assert!(known_short(root, "a"));
    assert!(!known_short(root, "b"), "changed inputs");

    // A run still going says nothing.
    record(root, 2, "a", InProgress, None, &[]);
    assert!(known_short(root, "a"));

    // The latest finished run decides: long in total, then failed.
    record(root, 3, "a", Current, Some(20), &[20_000, 10_000]);
    assert!(!known_short(root, "a"), "long");
    record(root, 4, "a", Current, Some(30), &[5_000]);
    assert!(known_short(root, "a"));
    record(root, 5, "a", Failed, Some(40), &[5_000]);
    assert!(!known_short(root, "a"), "failed");

    // A resumed step was not timed; a record without steps is unknown.
    record(root, 6, "a", Current, Some(50), &[0, 5_000]);
    assert!(!known_short(root, "a"), "resumed");
    record(root, 7, "a", Current, Some(60), &[]);
    assert!(!known_short(root, "a"), "no step times");
}

#[test]
fn corrupt_history_is_not_known_short() {
    let root = tempfile::tempdir().unwrap();
    record(
        root.path(),
        1,
        "a",
        PreparationState::Current,
        Some(10),
        &[5_000],
    );
    std::fs::write(
        root.path().join(".aethyme/run/preparation/session-2.json"),
        "{",
    )
    .unwrap();
    assert!(!known_short(root.path(), "a"));
}
