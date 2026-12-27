//! Steps and reports of the verify loop.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyLoopStepStatus {
    Pass,
    Fail,
    Skip,
}

impl VerifyLoopStepStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Skip => "skip",
        }
    }

    pub(super) fn is_ok(self) -> bool {
        matches!(self, Self::Pass | Self::Skip)
    }
}

impl serde::Serialize for VerifyLoopStepStatus {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

#[derive(Debug, serde::Serialize)]
pub struct VerifyLoopStep {
    pub name: &'static str,
    pub status: VerifyLoopStepStatus,
    pub detail: String,
    pub duration_ms: i64,
}

#[derive(Debug, serde::Serialize)]
pub struct VerifyLoopCommandReport {
    pub attempted: bool,
    pub command: Vec<String>,
    pub status: VerifyLoopStepStatus,
    pub exit_code: Option<i32>,
    pub duration_ms: i64,
    pub summary: String,
    pub stdout_tail: Vec<String>,
    pub stderr_tail: Vec<String>,
}

#[derive(Debug, serde::Serialize)]
pub struct VerifyLoopReport {
    pub ok: bool,
    pub integration_branch: String,
    pub tested_integration_head: String,
    pub current_integration_head: String,
    pub integration_moved: bool,
    pub message: String,
    pub steps: Vec<VerifyLoopStep>,
    pub quick_test: Option<QuickTestReport>,
    pub quick_test_error: Option<String>,
    pub doctor: Option<DoctorReport>,
    pub doctor_error: Option<String>,
    pub source_tests: VerifyLoopCommandReport,
}
