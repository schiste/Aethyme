//! Building refusals, listings and the rescue report.

use super::*;

impl Refusal {
    pub(super) fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
        }
    }
}

impl Listed {
    pub(super) fn of(items: &[String]) -> Self {
        Self {
            count: items.len() as u64,
            paths: items.iter().take(LIST_CAP).cloned().collect(),
            omitted: items.len().saturating_sub(LIST_CAP) as u64,
        }
    }
}

impl RescueReport {
    pub(super) fn new(main_root: &Path, apply: bool) -> Self {
        Self {
            schema_version: REPORT_SCHEMA,
            mode: if apply { "apply" } else { "plan" },
            outcome: "planned",
            refusal: None,
            checkout: main_root.to_string_lossy().into_owned(),
            branch: None,
            upstream_ref: None,
            head: None,
            upstream_head: None,
            behind: None,
            ahead: None,
            fetched: false,
            saves: Saves::default(),
            runtime_state_untouched: 0,
            rescue: Rescued::default(),
            moved_to: None,
            removed_untracked: 0,
            kept_untracked: Listed::default(),
            recovery: Vec::new(),
            notes: Vec::new(),
        }
    }

    pub(super) fn refused(mut self, refusal: Refusal) -> Self {
        self.outcome = "refused";
        self.refusal = Some(refusal);
        self
    }
}
