//! Trimming operation history: this rewrites and deletes jj history.

use super::*;

/// One pass. Only `hooks.abandon` takes the broker's JJ workspace lock.
pub(crate) fn trim(
    paths: &Paths<'_>,
    settings: &Settings,
    now: SystemTime,
    deadline: Instant,
    hooks: &mut Hooks<'_>,
) -> TrimSummary {
    let mut summary = TrimSummary::new(settings.mode);
    let prepared = prepare(paths, settings, now, hooks, &mut summary);
    let Some((mut protected, workspaces)) = prepared else {
        return summary;
    };
    if summary.operation_files <= settings.trigger()
        || summary.abandon.as_deref() == Some("abandoned")
    {
        return summary;
    }
    match read_marker(paths.marker) {
        Ok(Some(at)) if now_ms(now).saturating_sub(at) < settings.min_age.as_millis() as u64 => {
            summary.rule.skip("recent_abandon");
            return summary;
        }
        Ok(_) => {}
        Err(()) => {
            summary.rule.skip("abandon_marker_unreadable");
            return summary;
        }
    }
    if let Err(error) = protected.extend_from_workspaces(paths.repo, &workspaces) {
        summary.rule.skip(error.reason());
        return summary;
    }
    let _span = crate::phase_telemetry::span("jj_op_history_delete");
    delete_unprotected(
        paths.repo,
        &mut protected,
        settings,
        now,
        deadline,
        hooks,
        &mut summary,
    );
    summary
}
