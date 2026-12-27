//! The advisory capture step of a submit.

use super::*;

impl CaptureStep {
    /// The report, running a pending advisory capture now.
    pub(crate) fn finish(self, broker: &crate::Broker) -> SubmitCaptureReport {
        match self {
            Self::Done(report) => report,
            Self::Pending(advisory) => advisory.run(broker),
        }
    }
}

impl AdvisoryCapture {
    pub(crate) fn run(self, broker: &crate::Broker) -> SubmitCaptureReport {
        self.run_with(broker.main_root(), &mut |project| {
            broker.collaboration_store(project)
        })
    }

    /// Never returns an error, never unwinds, never waits for another
    /// capture's lock.
    pub(super) fn run_with(
        self,
        main_root: &Path,
        open: &mut OpenStore<'_>,
    ) -> SubmitCaptureReport {
        let name = self.capture.name;
        let source = self.capture.source;
        let worktree = self.capture.worktree().map(Path::to_path_buf);
        catch_unwind(AssertUnwindSafe(|| {
            self.capture.run(&self.base, &self.head, false, open)
        }))
        .unwrap_or_else(|_| {
            SubmitCaptureReport::new(name, source, CaptureStatus::Failed).problem(
                "panicked",
                "the advisory capture stopped unexpectedly; the legacy submit is unaffected".into(),
                "resubmit to retry the capture",
            )
        })
        .without_paths(&known_paths(main_root, worktree.as_deref()))
    }
}
