//! What an idle strip notes about refusals and notices.

use super::*;

pub(super) fn note_idle_refusal(report: &mut IdleStripReport, code: &'static str) {
    *report.strip.refused.entry(code.to_string()).or_default() += 1;
    crate::phase_telemetry::add(idle_refused_counter(code), Duration::ZERO);
}

/// The note left for a session whose directories the idle strip removed.
pub(crate) fn idle_strip_note(session_id: i64, stripped: &[String], idle_hours: i64) -> String {
    format!(
        "Session {session_id} had no activity for {idle_hours} hour(s) and no process in its \
         checkout, so its regenerable dependency directories were moved out for deletion: {}. \
         Nothing else changed: commits, staged and unstaged changes and every other file stay. \
         Its preparation now reads stale; run `aethyme broker submit prepare --session \
         {session_id}` before building or testing again.",
        stripped.join(", ")
    )
}

impl NoticeOutcome {
    pub(super) fn counter(self) -> &'static str {
        match self {
            Self::Written => "checkout_idle_strip_notice_written",
            Self::AlreadyPresent => "checkout_idle_strip_notice_already_present",
            Self::OtherNotice => "checkout_idle_strip_notice_skipped_other",
            Self::NotIgnored => "checkout_idle_strip_notice_skipped_not_ignored",
            Self::Tracked => "checkout_idle_strip_notice_skipped_tracked",
            Self::Failed => "checkout_idle_strip_notice_failed",
        }
    }
}
