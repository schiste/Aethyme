//! `broker gates`, `hooks`, `trust`, `quick-test` and `verify-loop`: verification.

use super::*;

mod check_commands;
mod doctor;
mod failures;
mod gates_command;
mod incidents;
mod reports;
mod trust_command;

pub(super) use check_commands::run_hooks;
pub(super) use check_commands::run_quick_test;
pub(super) use check_commands::run_verify_loop;
pub(super) use doctor::CliGateDoctorProgress;
pub(super) use doctor::render_gate_doctor;
pub(super) use doctor::render_semantic_gate_advice;
pub(super) use failures::aethyme_gates_load;
#[cfg(test)]
use failures::gate_rerun_note;
pub(super) use failures::gate_status_label;
pub(super) use failures::render_gate_failure_tail;
pub(super) use gates_command::run_gates;
use incidents::run_gate_incidents;
pub(super) use reports::render_hook_reports;
pub(super) use reports::render_quick_test_report;
pub(super) use reports::render_verify_loop_report;
pub(super) use trust_command::run_trust_command;

#[cfg(test)]
mod rerun_note_tests {
    use super::gate_rerun_note;

    #[test]
    fn only_a_mixed_test_failure_says_a_rerun_may_differ() {
        assert!(
            gate_rerun_note(true)
                .is_some_and(|note| note.contains("not reused, and a rerun may differ"))
        );
        assert_eq!(gate_rerun_note(false), None);
    }
}
