//! Status labels and the tail of a failed gate log.

use super::*;

pub(in super::super) fn aethyme_gates_load(
    main_root: &std::path::Path,
) -> Result<Vec<crate::Gate>, UsageError> {
    Ok(crate::load_gates(main_root)?)
}

pub(in super::super) fn gate_status_label(
    status: crate::GateStatus,
    failure_class: Option<crate::GateFailureClass>,
) -> String {
    match failure_class {
        Some(class) => format!("{}/{}", status.as_str(), class.as_str()),
        None => status.as_str().to_string(),
    }
}

pub(in super::super) const GATE_FAILURE_TAIL_LINES: usize = 20;

pub(in super::super) const GATE_FAILURE_TAIL_BYTES: usize = 16 * 1024;

pub(super) fn gate_rerun_note(environment_text_test_failure: bool) -> Option<&'static str> {
    environment_text_test_failure.then_some(
        "tests failed and the log also contains environment error text; \
         this failure is not reused, and a rerun may differ",
    )
}

pub(in super::super) fn render_gate_failure_tail(outcome: &crate::gates::GateRunOutcome) {
    if outcome.status == crate::GateStatus::Pass {
        return;
    }
    if let Some(note) = gate_rerun_note(outcome.environment_text_test_failure) {
        eprintln!("gate {}: {note}", outcome.gate);
    }
    let Some(path) = outcome.log_path.as_deref() else {
        return;
    };
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    let start = bytes.len().saturating_sub(GATE_FAILURE_TAIL_BYTES);
    let text = String::from_utf8_lossy(&bytes[start..]);
    // aethyme writes an environment header into every gate log, so it has to
    // be held out of the count and the label here: reporting our own line as
    // "gate <name> output" would misattribute it, and on a gate that failed in
    // one line it would double the tail an operator is asked to read.
    let (environment, produced): (Vec<&str>, Vec<&str>) = text
        .lines()
        .partition(|line| line.starts_with(crate::git::SUBPROCESS_PATH_NOTE_PREFIX));
    let mut lines = produced
        .into_iter()
        .rev()
        .take(GATE_FAILURE_TAIL_LINES)
        .collect::<Vec<_>>();
    lines.reverse();
    if lines.is_empty() && environment.is_empty() {
        return;
    }
    if !lines.is_empty() {
        eprintln!(
            "gate {} output (last {} line(s)):",
            outcome.gate,
            lines.len()
        );
        for line in lines {
            eprintln!("  {line}");
        }
    }
    // After the output, not before: the failure is what the operator came for,
    // and this is the context for deciding whether to believe it.
    for line in environment {
        eprintln!("  {line}");
    }
}
