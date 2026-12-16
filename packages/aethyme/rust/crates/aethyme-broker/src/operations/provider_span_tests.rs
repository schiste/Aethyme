//! A coordinated provider command is timed as a child process, whatever the
//! provider (`gh` is no push, so it had no span of its own).

use std::process::Command;
use std::time::Duration;

use super::{AdmissionDeadline, output_within_capture_limit};
use crate::phase_telemetry::{Recorder, install};

#[test]
fn a_provider_process_is_recorded_as_child_time() {
    let recorder = Recorder::default();
    let _installed = install(recorder.clone());
    let mut command = Command::new("sh");
    command.args(["-c", "sleep 0.05"]);
    let output = output_within_capture_limit(
        command,
        AdmissionDeadline::start_with_budget(Some(Duration::from_secs(10))),
        "owner/repository",
        "running a provider test",
        None,
        1024,
    )
    .unwrap();
    assert!(output.status.success());
    let (millis, counts) = recorder.totals();
    assert_eq!(counts.get("subprocess_other"), Some(&1), "{counts:?}");
    assert!(millis["subprocess_other"] >= 40, "{millis:?}");
}
