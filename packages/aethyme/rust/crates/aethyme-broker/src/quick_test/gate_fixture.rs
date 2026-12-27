//! The fixture gate and the evidence read back from its runs.

use std::path::Path;

use super::{FIXTURE_GATE_NAME, QuickTestGateOutcome};
use crate::gates::GateRunOutcome;

pub(super) fn install_gate_fixture(repo: &Path) -> Result<(), std::io::Error> {
    std::fs::write(repo.join("PASS_GATE"), "ok\n")?;
    std::fs::write(
        repo.join(".aethyme/gates.toml"),
        format!(
            r#"[[gate]]
name = "{FIXTURE_GATE_NAME}"
command = "test -f PASS_GATE"
cost = 1
cache = false
"#
        ),
    )?;
    Ok(())
}

pub(super) fn find_gate_outcome(outcomes: &[GateRunOutcome]) -> Option<&GateRunOutcome> {
    outcomes
        .iter()
        .find(|outcome| outcome.gate == FIXTURE_GATE_NAME)
}

pub(super) fn gate_outcomes(outcomes: &[GateRunOutcome]) -> Vec<QuickTestGateOutcome> {
    outcomes
        .iter()
        .map(|outcome| QuickTestGateOutcome {
            gate: outcome.gate.clone(),
            tree_hash: outcome.tree_hash.clone(),
            status: outcome.status,
            failure_class: outcome.failure_class,
            cached: outcome.cached,
            exit_code: outcome.exit_code,
        })
        .collect()
}
