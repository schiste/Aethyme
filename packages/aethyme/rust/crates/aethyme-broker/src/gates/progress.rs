//! Reporting gate progress.

use super::*;

/// Sink for human-readable gate progress. Production uses stderr; tests can
/// inject a collector without changing child stdout/stderr capture.
pub trait GateProgressSink: Send + Sync {
    /// An early verification observes the current candidate while it runs.
    /// Normal gate invocations use the default and are never interrupted here.
    fn early_verification_cancelled(&self) -> Option<bool> {
        None
    }

    fn report(&self, line: &str);
}

pub(super) struct StderrGateProgressSink;

impl GateProgressSink for StderrGateProgressSink {
    fn report(&self, line: &str) {
        eprintln!("{line}");
        crate::operations::emit_operation_progress(line);
    }
}

/// The stderr sink, also recording each line as the submit's last progress so
/// `broker status` can show what a running submit last did.
pub(super) struct SubmitGateProgressSink<'a> {
    pub(super) progress: &'a crate::submit_progress::SubmitProgress,
}

impl GateProgressSink for SubmitGateProgressSink<'_> {
    fn report(&self, line: &str) {
        StderrGateProgressSink.report(line);
        self.progress.progress(line, true);
    }
}
