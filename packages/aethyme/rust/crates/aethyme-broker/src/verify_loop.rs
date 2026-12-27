//! Built-in end-to-end broker verification loop.

use crate::bounded_output::tail_lines;
use crate::{Broker, BrokerOpError, DoctorReport, GitRepo, QuickTestReport};
use std::path::Path;
use std::process::Command;

mod formatting;
mod report_types;
mod source_run;
mod steps;

use formatting::now_ms;
use formatting::short_commit;
pub use report_types::VerifyLoopCommandReport;
pub use report_types::VerifyLoopReport;
pub use report_types::VerifyLoopStep;
pub use report_types::VerifyLoopStepStatus;
use source_run::run_source_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VersionDriftStatus;

    #[test]
    fn tail_lines_keeps_last_non_empty_lines() {
        assert_eq!(
            tail_lines("a\n\nb\nc\nd\n", 2),
            vec!["c".to_string(), "d".to_string()]
        );
    }

    #[test]
    fn skipped_source_tests_are_ok_for_non_source_repos() {
        let tmp = tempfile::tempdir().unwrap();
        let report = run_source_tests(tmp.path());
        assert_eq!(report.status, VerifyLoopStepStatus::Skip);
        assert!(!report.attempted);
        assert!(report.status.is_ok());
    }

    #[test]
    fn integration_move_message_names_old_and_current_tips() {
        let tested = "aaaaaaaaaaaa0000000000000000000000000000";
        let current = "bbbbbbbbbbbb0000000000000000000000000000";
        let detail = format!(
            "tested old tip {}; current tip {}; rerun needed",
            short_commit(tested),
            short_commit(current)
        );
        assert_eq!(
            detail,
            "tested old tip aaaaaaaaaaaa; current tip bbbbbbbbbbbb; rerun needed"
        );
    }

    #[test]
    fn doctor_drift_status_is_a_failure_signal() {
        assert!(VersionDriftStatus::BehindIntegration.is_drift());
    }
}
