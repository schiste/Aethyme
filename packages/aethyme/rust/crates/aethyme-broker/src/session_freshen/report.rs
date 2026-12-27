//! Building the freshening report.

use super::*;

impl FreshenReport {
    pub(super) fn new(stage: FreshenStage) -> Self {
        Self {
            stage: stage.as_str(),
            status: "skipped",
            before_behind: None,
            after_behind: None,
            reason: None,
            skipped_reason: None,
            strategy: None,
            conflicts: Vec::new(),
            notice: None,
        }
    }

    pub(crate) fn not_run(stage: FreshenStage, reason: &str) -> Self {
        Self::new(stage).skip(reason, None)
    }

    pub(super) fn skip(mut self, reason: &str, notice: Option<String>) -> Self {
        self.skipped_reason = Some(reason.to_string());
        self.notice = notice;
        self
    }

    pub(super) fn fail(mut self, reason: &str, notice: String) -> Self {
        self.status = "failed";
        self.skip(reason, Some(notice))
    }
}
