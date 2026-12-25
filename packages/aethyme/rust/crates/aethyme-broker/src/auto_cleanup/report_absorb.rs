//! Folding retirement results into a report.

use super::*;

impl AutoCleanupReport {
    /// Give every kept checkout its machine-readable code.
    pub(crate) fn assign_kept_codes(&mut self) {
        for kept in &mut self.kept {
            if kept.code.is_empty() {
                kept.code = kept_reason_code(&kept.reason).to_string();
            }
            if kept.code == "ownership_reproof_refused" && kept.ownership_reproof.is_none() {
                kept.ownership_reproof = Some(OWNERSHIP_REPROOF_DEVICE_RENUMBER.to_string());
            }
            if kept.code == "gate_running" && kept.gate_keep.is_none() {
                kept.gate_keep = gate_keep_kind(&kept.reason).map(str::to_string);
            }
        }
    }

    /// Fold one retirement summary's landed-lane counts into this report.
    pub(super) fn absorb_landed_retirement(&mut self, retirement: &SessionRetirementSummary) {
        self.landed_sessions_examined = self
            .landed_sessions_examined
            .saturating_add(retirement.landed_examined);
        self.landed_sessions_closed = self
            .landed_sessions_closed
            .saturating_add(retirement.landed_closed);
        for (reason, count) in &retirement.landed_declined {
            let entry = self
                .landed_sessions_declined
                .entry((*reason).to_string())
                .or_default();
            *entry = entry.saturating_add(*count);
        }
        if retirement.cursor.is_some() {
            self.retirement_cursor = retirement.cursor;
        }
        self.landed_retirement_elapsed_ms = self
            .landed_retirement_elapsed_ms
            .saturating_add(retirement.landed_elapsed_ms);
        self.merged_pull_request_sessions_examined = self
            .merged_pull_request_sessions_examined
            .saturating_add(retirement.merged_examined);
        self.merged_pull_request_sessions_closed = self
            .merged_pull_request_sessions_closed
            .saturating_add(retirement.merged_closed);
        self.abandonment_sessions_examined = self
            .abandonment_sessions_examined
            .saturating_add(retirement.abandonment_examined);
        self.abandonment_sessions_closed = self
            .abandonment_sessions_closed
            .saturating_add(retirement.abandonment_closed);
        for (reason, count) in &retirement.abandonment_kept {
            let entry = self
                .abandonment_sessions_kept
                .entry((*reason).to_string())
                .or_default();
            *entry = entry.saturating_add(*count);
        }
        if self.retirement_cursor_start.is_none() {
            self.retirement_cursor_start = retirement.cursor_start;
        }
        for (evidence, count) in &retirement.closed_by_holder_evidence {
            let entry = self
                .sessions_closed_by_holder_evidence
                .entry((*evidence).to_string())
                .or_default();
            *entry = entry.saturating_add(*count);
        }
        for (reason, count) in &retirement.closed_by_reason {
            let entry = self
                .sessions_closed_by_reason
                .entry((*reason).to_string())
                .or_default();
            *entry = entry.saturating_add(*count);
        }
    }

    /// Fold a later report's landed-lane counts into this aggregate, as the
    /// background retirement worker does across its passes.
    pub(crate) fn absorb_landed_report(&mut self, later: &AutoCleanupReport) {
        self.landed_sessions_examined = self
            .landed_sessions_examined
            .saturating_add(later.landed_sessions_examined);
        self.landed_sessions_closed = self
            .landed_sessions_closed
            .saturating_add(later.landed_sessions_closed);
        for (reason, count) in &later.landed_sessions_declined {
            let entry = self
                .landed_sessions_declined
                .entry(reason.clone())
                .or_default();
            *entry = entry.saturating_add(*count);
        }
        if later.retirement_cursor.is_some() {
            self.retirement_cursor = later.retirement_cursor;
        }
        self.landed_retirement_elapsed_ms = self
            .landed_retirement_elapsed_ms
            .saturating_add(later.landed_retirement_elapsed_ms);
        self.merged_pull_request_sessions_examined = self
            .merged_pull_request_sessions_examined
            .saturating_add(later.merged_pull_request_sessions_examined);
        self.merged_pull_request_sessions_closed = self
            .merged_pull_request_sessions_closed
            .saturating_add(later.merged_pull_request_sessions_closed);
        self.abandonment_sessions_examined = self
            .abandonment_sessions_examined
            .saturating_add(later.abandonment_sessions_examined);
        self.abandonment_sessions_closed = self
            .abandonment_sessions_closed
            .saturating_add(later.abandonment_sessions_closed);
        for (reason, count) in &later.abandonment_sessions_kept {
            let entry = self
                .abandonment_sessions_kept
                .entry(reason.clone())
                .or_default();
            *entry = entry.saturating_add(*count);
        }
        if self.retirement_cursor_start.is_none() {
            self.retirement_cursor_start = later.retirement_cursor_start;
        }
        self.missing_checkout_examined = self
            .missing_checkout_examined
            .saturating_add(later.missing_checkout_examined);
        self.missing_checkout_finished = self
            .missing_checkout_finished
            .saturating_add(later.missing_checkout_finished);
        for (code, count) in &later.missing_checkout_kept {
            let entry = self.missing_checkout_kept.entry(code.clone()).or_default();
            *entry = entry.saturating_add(*count);
        }
        for (evidence, count) in &later.sessions_closed_by_holder_evidence {
            let entry = self
                .sessions_closed_by_holder_evidence
                .entry(evidence.clone())
                .or_default();
            *entry = entry.saturating_add(*count);
        }
        for (reason, count) in &later.sessions_closed_by_reason {
            let entry = self
                .sessions_closed_by_reason
                .entry(reason.clone())
                .or_default();
            *entry = entry.saturating_add(*count);
        }
    }

    /// Carry the retirement counts of `previous` into a report whose own
    /// retirement lane judged nothing (a broker open's sliver, `gc plan`'s
    /// zero-budget pass), so `status` keeps showing what the worker did.
    pub(super) fn carry_retirement_counts(&mut self, previous: &AutoCleanupReport) {
        self.landed_sessions_examined = previous.landed_sessions_examined;
        self.landed_sessions_closed = previous.landed_sessions_closed;
        self.landed_sessions_declined = previous.landed_sessions_declined.clone();
        self.landed_retirement_elapsed_ms = previous.landed_retirement_elapsed_ms;
        self.merged_pull_request_sessions_examined = previous.merged_pull_request_sessions_examined;
        self.merged_pull_request_sessions_closed = previous.merged_pull_request_sessions_closed;
        self.sessions_closed_by_reason = previous.sessions_closed_by_reason.clone();
        self.abandonment_sessions_examined = previous.abandonment_sessions_examined;
        self.abandonment_sessions_closed = previous.abandonment_sessions_closed;
        self.abandonment_sessions_kept = previous.abandonment_sessions_kept.clone();
        self.retirement_cursor_start = previous.retirement_cursor_start;
        self.sessions_closed_by_holder_evidence =
            previous.sessions_closed_by_holder_evidence.clone();
        self.retirement_evaluated_at_ms = previous
            .retirement_evaluated_at_ms
            .or(Some(previous.evaluated_at_ms));
        if self.retirement_cursor.is_none() {
            self.retirement_cursor = previous.retirement_cursor;
        }
    }
}
