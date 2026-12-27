//! The scratch directory, overlaps and working agreement as text.

use super::*;

/// Appended to the scratch instruction when the session has a directory:
/// `/tmp` by name is the one temp path no variable redirects, and nothing
/// records or removes what lands there.
pub(super) const SCRATCH_NOT_TMP: &str = "Logs and throwaway checkouts go there too; never write to /tmp by name (no variable redirects it and nothing removes it).";

/// What to put in the scratch directory, or why there is none.
pub(super) fn scratch_note(scratch: &crate::broker::SessionScratch) -> std::borrow::Cow<'_, str> {
    if scratch.path.is_some() {
        format!("{} {SCRATCH_NOT_TMP}", scratch.note).into()
    } else {
        scratch.note.as_str().into()
    }
}

/// The session's scratch directory, under the working agreement.
pub(super) fn render_scratch(scratch: &crate::broker::SessionScratch) {
    match &scratch.path {
        Some(path) => {
            out!("Scratch directory: {}", path.display());
            out!("  {}", scratch_note(scratch));
        }
        None => out!(
            "note: no scratch directory for this session: {}",
            scratch.note
        ),
    }
}

pub(super) fn render_planned_path_pr_overlaps(check: &crate::PlannedPathPrOverlapCheck) {
    if !check.cache_available {
        out!(
            "warning: planned-path open-PR overlap is unavailable: {}",
            check
                .warning
                .as_deref()
                .unwrap_or("the cached listing could not be checked")
        );
        return;
    }
    for overlap in &check.overlaps {
        let shown = overlap.files.iter().take(5).cloned().collect::<Vec<_>>();
        out!(
            "Heads-up: open PR #{} also changes planned path(s) {} ({}); this is path-only, line conflicts are not evaluated",
            overlap.pr,
            shown.join(", "),
            overlap.url,
        );
    }
    if !check.unknown_prs.is_empty() {
        let prs = check
            .unknown_prs
            .iter()
            .take(5)
            .map(|pr| format!("#{pr}"))
            .collect::<Vec<_>>()
            .join(", ");
        out!(
            "note: planned-path overlap is unknown for open PR(s) {prs}; their cached changed paths are unavailable"
        );
    }
    if check.listing_may_be_truncated {
        out!(
            "note: the cached open-PR listing reached its {}-PR limit; additional open PRs may be omitted",
            check.checked_open_pr_limit
        );
    }
}

/// The working agreement, as a compact numbered block. A disabled agreement
/// prints nothing; an ignored configuration prints why.
pub(super) fn render_guidance(guidance: &crate::session_guidance::SessionGuidance) {
    if let Some(warning) = &guidance.warning {
        out!("warning: {warning}");
    }
    if !guidance.lines.is_empty() {
        out!("Working agreement:");
        for (index, line) in guidance.lines.iter().enumerate() {
            out!("  {}. {line}", index + 1);
        }
    }
    // Policy rather than guidance: shown even when the agreement is off.
    out!("Standing authorizations ([authorization] in .aethyme/config.toml):");
    for line in guidance.authorizations.agreement_lines() {
        out!("  - {line}");
    }
}
