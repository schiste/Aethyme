//! What submit reports about its capture.

use super::*;

impl SubmitCaptureReport {
    pub(super) fn new(
        policy: &'static str,
        config_source: &'static str,
        status: CaptureStatus,
    ) -> Self {
        Self {
            schema: SUBMIT_CAPTURE_SCHEMA,
            policy,
            config_source,
            status,
            operation_id: None,
            base_commit: None,
            result_commit: None,
            receipt: None,
            code: None,
            detail: None,
            next_action: None,
            ignored_settings: Vec::new(),
        }
    }

    pub(super) fn problem(mut self, code: &str, detail: String, next_action: &str) -> Self {
        self.code = Some(code.to_string());
        self.detail = Some(detail);
        self.next_action = Some(next_action.to_string());
        self
    }

    /// Replace host paths in `detail` with placeholders.
    pub(super) fn without_paths(mut self, known: &[(PathBuf, &str)]) -> Self {
        self.detail = self.detail.map(|detail| path_free(&detail, known));
        self
    }

    /// One line for the human output.
    pub fn summary(&self) -> String {
        let line = self.outcome_line();
        if self.ignored_settings.is_empty() {
            return line;
        }
        format!(
            "{line}\ncollaboration capture: warning: ignored [collaboration] {} this binary \
             does not implement: {}",
            if self.ignored_settings.len() == 1 {
                "setting"
            } else {
                "settings"
            },
            self.ignored_settings.join(", ")
        )
    }
}
