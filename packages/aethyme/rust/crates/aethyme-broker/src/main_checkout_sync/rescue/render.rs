//! Printing a rescue report.

use super::*;

/// The human form of a report.
pub(crate) fn render_text(report: &RescueReport) -> String {
    // Appends one formatted line. Writing into a String cannot fail, so this
    // keeps the render free of discarded `fmt::Result`s.
    macro_rules! emit {
        ($t:ident, $($arg:tt)*) => {{
            $t.push_str(&format!($($arg)*));
            $t.push('\n');
        }};
    }
    let mut text = String::new();
    let verb = match report.outcome {
        "planned" => "Plan (nothing was changed; add --apply to execute)",
        "rescued" => "Rescued",
        "interrupted" => "Interrupted",
        _ => "Refused",
    };
    emit!(text, "main-checkout rescue: {verb}");
    emit!(text, "  checkout: {}", report.checkout);
    if let (Some(branch), Some(upstream)) = (&report.branch, &report.upstream_ref) {
        emit!(
            text,
            "  {branch} is {} behind and {} ahead of {upstream}",
            report.behind.unwrap_or(0),
            report.ahead.unwrap_or(0)
        );
    }
    if let Some(refusal) = &report.refusal {
        emit!(text, "  refused ({}): {}", refusal.reason, refusal.message);
    }
    let sections = [
        ("local commits", &report.saves.local_commits),
        ("staged", &report.saves.staged),
        ("unstaged", &report.saves.unstaged),
        ("untracked", &report.saves.untracked),
    ];
    if report.head.is_some() {
        emit!(
            text,
            "  {}:",
            if report.mode == "plan" {
                "would save"
            } else {
                "saved"
            }
        );
        for (label, listed) in sections {
            emit!(text, "    {label}: {}", listed.count);
            for path in &listed.paths {
                emit!(text, "      {path}");
            }
            if listed.omitted > 0 {
                emit!(text, "      ... and {} more", listed.omitted);
            }
        }
        if report.runtime_state_untouched > 0 {
            emit!(
                text,
                "    untouched: {} untracked entr{} under .aethyme/",
                report.runtime_state_untouched,
                if report.runtime_state_untouched == 1 {
                    "y"
                } else {
                    "ies"
                }
            );
        }
        if let (Some(from), Some(to)) = (&report.head, &report.upstream_head) {
            emit!(
                text,
                "  {} to {to} (from {from})",
                if report.moved_to.is_some() {
                    "moved"
                } else {
                    "would move"
                }
            );
        }
    }
    if let Some(reference) = &report.rescue.reference {
        emit!(text, "  rescue ref: {reference}");
    }
    if let Some(bundle) = &report.rescue.bundle {
        emit!(text, "  bundle: {bundle}");
    }
    if report.outcome == "rescued" {
        emit!(
            text,
            "  removed {} untracked file(s) the snapshot holds exactly; kept {}",
            report.removed_untracked,
            report.kept_untracked.count
        );
        for path in &report.kept_untracked.paths {
            emit!(text, "    kept: {path}");
        }
    }
    for note in &report.notes {
        emit!(text, "  note: {note}");
    }
    if !report.recovery.is_empty() {
        emit!(text, "  to get anything back:");
        for command in &report.recovery {
            emit!(text, "    {command}");
        }
    }
    text
}
