//! Recording linkage health and advising when it degrades.

use super::*;

/// Record whether this applied pass could read every source of links.
pub(super) fn record_pass_health(index: &Index, report: &RunReport) {
    let previous = index
        .meta(META_DEGRADED_PASSES)
        .ok()
        .flatten()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let passes = if report.linkage_degraded {
        previous + 1
    } else {
        0
    };
    let issues = serde_json::to_string(&report.linkage_issues).unwrap_or_default();
    crate::warn_unrecorded(
        "record transcript linkage health",
        index
            .set_meta(META_DEGRADED_PASSES, &passes.to_string())
            .and_then(|()| index.set_meta(META_LAST_ISSUES, &issues)),
    );
}

/// Linkage health as the index last recorded it.
pub(super) fn pass_health(index: &Index) -> (u64, Option<LinkageIssues>) {
    let passes = index
        .meta(META_DEGRADED_PASSES)
        .ok()
        .flatten()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let issues = index
        .meta(META_LAST_ISSUES)
        .ok()
        .flatten()
        .and_then(|value| serde_json::from_str(&value).ok());
    (passes, issues)
}

/// The `broker status` advice for linkage that stayed degraded for
/// [`DEGRADED_PASSES_FOR_ADVICE`] passes, from `index`.
pub(crate) fn linkage_advice_from(index: &Index) -> Option<crate::StatusAdvice> {
    let (passes, issues) = pass_health(index);
    if passes < DEGRADED_PASSES_FOR_ADVICE {
        return None;
    }
    let kinds = issues.unwrap_or_default().kinds();
    Some(crate::StatusAdvice {
        id: "transcripts.linkage-degraded",
        severity: crate::StatusAdviceSeverity::Warning,
        reason: "transcript archiving could not read every source of session links for several passes",
        summary: format!(
            "the last {passes} transcript archive passes skipped every unlinked transcript because session links could not all be read ({})",
            if kinds.is_empty() {
                "unknown cause".to_string()
            } else {
                kinds.join(", ")
            }
        ),
        session_id: None,
        queue_entry_id: None,
        evidence: kinds,
        commands: vec!["aethyme transcripts status".into()],
    })
}

/// The advice for this host, when transcript archiving is enabled here
/// (explicitly or by default).
pub(crate) fn linkage_degraded_advice() -> Option<crate::StatusAdvice> {
    if crate::gc::background_process_is_suppressed() {
        return None;
    }
    let (environment, config) = super::super::host_settings()?;
    if !config.archive {
        return None;
    }
    let index = Index::open_existing(&environment.host_dir).ok()??;
    linkage_advice_from(&index)
}
