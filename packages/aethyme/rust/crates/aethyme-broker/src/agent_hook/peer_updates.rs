//! Render peer views and report only what changed.

use super::*;

pub(crate) fn render_peer_information(view: &serde_json::Value) -> Option<String> {
    use std::fmt::Write as _;
    let decision = &view["pre_edit"];
    let action = decision["action"].as_str()?;
    let instruction = decision["instruction"].as_str()?;
    // `wait` is the stable machine value for "an earlier session overlaps";
    // rendered as a bare word it read as a block, which a path lease never is.
    let shown = if action == "wait"
        && decision["peer"]["session_id"].is_i64()
        && decision["instruction"].as_str() == Some(OVERLAP_WAIT_INSTRUCTION)
    {
        "coordinate"
    } else {
        action
    };
    let mut text = format!("Before editing: {shown}. {instruction}");
    if let Some(peer_id) = decision["peer"]["session_id"].as_i64() {
        write!(text, "\nPeer session {peer_id}").expect("writing to String is infallible");
        if !decision["peer"]["task"].is_null() {
            write!(text, " assignment: {}", decision["peer"]["task"])
                .expect("writing to String is infallible");
        }
    }
    if let Some(command) = decision["command"].as_str() {
        write!(text, "\nIf confirmed and unchanged: {command}")
            .expect("writing to String is infallible");
    }
    let leases = view["lease_count"].as_u64().unwrap_or(0);
    let scopes = view["scope_count"].as_u64().unwrap_or(0);
    if leases == 0 && scopes == 0 {
        return Some(text);
    }
    write!(
        text,
        "\nCoordination: {leases} recorded path overlap(s), {scopes} matching declared scope(s) ({}).",
        crate::lease_wording::PATH_LEASE_INFORMATIONAL
    )
    .expect("writing to String is infallible");
    for entry in view["leases"].as_array().into_iter().flatten().take(3) {
        if entry[1] == entry[2] {
            write!(
                text,
                "\n  session {} is also editing {}.",
                entry[0], entry[2]
            )
            .expect("writing to String is infallible");
        } else {
            write!(
                text,
                "\n  session {} is also editing {}, which overlaps your {}.",
                entry[0], entry[2], entry[1]
            )
            .expect("writing to String is infallible");
        }
    }
    for entry in view["scopes"]
        .as_array()
        .into_iter()
        .flatten()
        .take(3usize.saturating_sub(leases.min(3) as usize))
    {
        write!(
            text,
            "\n  session {} shares declared {} scope {}.",
            entry[0], entry[1], entry[2]
        )
        .expect("writing to String is infallible");
    }
    Some(text)
}

/// Emit recorded peer changes once at hook boundaries. The file lock prevents
/// concurrent hooks from overwriting each other's observed revision.
pub(super) fn peer_view_update(broker: &Broker, session: &Session, force: bool) -> Option<String> {
    recorded_peer_view_update(broker.store_ref(), broker.main_root(), session.id, force)
}

pub(super) fn recorded_peer_view_update(
    store: &BrokerStore,
    main_root: &std::path::Path,
    session_id: i64,
    force: bool,
) -> Option<String> {
    let path = hook_state_path(main_root, "hook-peer-view", session_id)?;
    let parent = path.parent()?;
    std::fs::create_dir_all(parent).ok()?;
    let file = crate::file_lock::open_lock_file(&path.with_extension("lock")).ok()?;
    let _guard = crate::file_lock::ExclusiveFileLock::try_acquire(file).ok()??;
    let previous: Option<serde_json::Value> = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let (mut current, rows_digest) = recorded_peer_view_with_rows_digest(store, session_id).ok()?;
    current["rows_digest"] = serde_json::Value::String(rows_digest);
    let has_relevance = current["lease_count"].as_u64().unwrap_or(0) > 0
        || current["scope_count"].as_u64().unwrap_or(0) > 0;
    if !force && previous.as_ref() == Some(&current) {
        return None;
    }
    if !force
        && previous
            .as_ref()
            .is_some_and(|previous| coordination_repeat(previous, &current))
    {
        // Same overlaps, same decision: only a peer's liveness, task label
        // or a digest input moved. Keep the new baseline, say nothing.
        crate::phase_telemetry::add(
            "hook_coordination_repeat_suppressed",
            std::time::Duration::ZERO,
        );
        save_hook_state(Some(&path), &current);
        return None;
    }
    if !force && previous.is_none() && !has_relevance {
        save_hook_state(Some(&path), &current);
        return None;
    }
    PENDING_PEER_VIEWS.with(|pending| {
        pending
            .borrow_mut()
            .push((path, current.clone(), Some(_guard)))
    });
    render_peer_information(&current)
}

/// Whether `current` tells the agent nothing `previous` did not: the same
/// overlapping paths and declared scopes with the same peers (every row, by
/// `rows_digest`), and the same pre-edit decision and instruction about the
/// same peer. A peer flipping between active and
/// idle, or renaming its task, used to re-inject every coordination line at
/// the next prompt or tool boundary.
pub(super) fn coordination_repeat(
    previous: &serde_json::Value,
    current: &serde_json::Value,
) -> bool {
    let key = |view: &serde_json::Value| {
        serde_json::json!([
            view["lease_count"],
            view["scope_count"],
            view["rows_digest"],
            view["pre_edit"]["action"],
            view["pre_edit"]["instruction"],
            view["pre_edit"]["peer"]["session_id"],
        ])
    };
    // A baseline saved before `rows_digest` existed is never a repeat.
    !previous["pre_edit"].is_null()
        && previous["rows_digest"].is_string()
        && key(previous) == key(current)
}
