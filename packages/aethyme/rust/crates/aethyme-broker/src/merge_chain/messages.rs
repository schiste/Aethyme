//! Progress and stop messages.

use super::*;

impl Stage {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Inspect => "inspect",
            Self::Ready => "ready",
            Self::UpdateBranch => "update-branch",
            Self::Checks => "checks",
            Self::Merge => "merge",
            Self::MainChecks => "main-checks",
        }
    }
}

pub(super) fn rerun_hint() -> &'static str {
    "re-run the same merge-chain command; pull requests already merged are skipped \
     and the last one's default-branch checks are verified again"
}

impl<R: ChainReader, W: ChainWriter, C: ChainClock> Chain<'_, R, W, C> {
    pub(super) fn say(&mut self, line: String) {
        (self.progress)(line);
    }

    pub(super) fn stop(
        &self,
        number: u64,
        stage: Stage,
        reason: impl Into<String>,
        next_action: impl Into<String>,
        exit_code: u8,
    ) -> Box<ChainStop> {
        Box::new(ChainStop {
            pull_request: number,
            stage,
            head: None,
            merge_commit: None,
            reason: reason.into(),
            next_action: next_action.into(),
            exit_code,
        })
    }
}
