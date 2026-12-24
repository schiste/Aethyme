//! Check, overlap and conflict warnings.

use super::*;

pub(in super::super) fn print_checks(checks: &[crate::init::Check]) {
    for check in checks {
        let tag = match check.status {
            crate::init::CheckStatus::Pass => "pass",
            crate::init::CheckStatus::Created => "created",
            crate::init::CheckStatus::Warn => "warn",
            crate::init::CheckStatus::Fail => "FAIL",
            crate::init::CheckStatus::Skipped => "skip",
        };
        out!("{tag:<8} {:<28} {}", check.id, check.detail);
    }
}

pub(in super::super) fn print_overlap_warnings(pairs: &[crate::OverlapPair]) {
    for pair in pairs {
        let more = pair.paths_count.saturating_sub(pair.sample_paths.len());
        let more = if more > 0 {
            format!(" (+{more} more)")
        } else {
            String::new()
        };
        match pair.severity {
            crate::OverlapSeverity::High => eprintln!(
                "note: path overlap ({}): sessions {} and {} changed the same lines in {}{more} ({})",
                crate::lease_wording::merge_conflict_risk(Some("high")),
                pair.session_a,
                pair.session_b,
                pair.sample_paths.join(", "),
                crate::lease_wording::PATH_LEASE_INFORMATIONAL
            ),
            crate::OverlapSeverity::Low => eprintln!(
                "note: path overlap ({}): sessions {} and {} both edit {}{more}; {}",
                crate::lease_wording::merge_conflict_risk(Some("low")),
                pair.session_a,
                pair.session_b,
                pair.sample_paths.join(", "),
                pair.reason
            ),
        }
    }
}

pub(in super::super) fn print_promoted_conflict_warnings(conflicts: &[crate::PromotedConflict]) {
    for conflict in conflicts {
        eprintln!(
            "⚠ promoted conflict: session {} is touching {}; integration already changed {}",
            conflict.session_id, conflict.session_path, conflict.promoted_path
        );
    }
}

pub(in super::super) fn render_capped<T>(
    items: &[T],
    cap: usize,
    detail: bool,
    mut render: impl FnMut(&T),
) {
    let shown = if detail {
        items.len()
    } else {
        cap.min(items.len())
    };
    for item in &items[..shown] {
        render(item);
    }
    if shown < items.len() {
        out!(
            "    ... and {} more; rerun with --detail to list them",
            items.len() - shown
        );
    }
}
