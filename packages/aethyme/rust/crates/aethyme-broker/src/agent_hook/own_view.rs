//! Changes to the session's own view.

use super::*;

pub(super) fn own_view_update(broker: &Broker, session: &Session, force: bool) -> Option<String> {
    let path = hook_state_path(broker.main_root(), "hook-own-view", session.id)?;
    std::fs::create_dir_all(path.parent()?).ok()?;
    let file = crate::file_lock::open_lock_file(&path.with_extension("lock")).ok()?;
    let guard = crate::file_lock::ExclusiveFileLock::try_acquire(file).ok()??;
    let previous: serde_json::Value = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let now = now_ms();
    if !force && recent_own_view(&previous, now) {
        return None;
    }

    let coordination = session_coordination(broker, Some(session.id));
    let view =
        crate::cli::status_extras::routine_session_block(broker, session.id, &coordination).ok()?;
    let brief = crate::cli::status_extras::render_routine_session(&view, false);
    let information = coordination.information;
    let mut messages = Vec::new();
    if force {
        messages.push(crate::cli::status_extras::render_routine_session(
            &view, true,
        ));
    } else if previous["brief"].as_str() != Some(&brief) {
        messages.push(brief.clone());
    }
    let summary = render_repository_information(&information);
    let previous_summary = (!previous["information"].is_null())
        .then(|| render_repository_information(&previous["information"]))
        .flatten();
    if summary != previous_summary {
        messages.push(summary.unwrap_or_else(|| {
            "Repository information: no recorded stale sessions or other coordination warnings."
                .into()
        }));
    }
    let record =
        serde_json::json!({"checked_at_ms": now, "brief": brief, "information": information});
    if messages.is_empty() {
        save_hook_state(Some(&path), &record);
        return None;
    }
    PENDING_PEER_VIEWS.with(|pending| pending.borrow_mut().push((path, record, Some(guard))));
    Some(messages.join("\n"))
}

pub(super) fn recent_own_view(view: &serde_json::Value, now: i64) -> bool {
    view["checked_at_ms"]
        .as_i64()
        .is_some_and(|at| now >= at && now - at < 30_000)
}
