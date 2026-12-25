//! Sessions that are using the main checkout itself.

use super::*;

/// Whether one session adopted on the primary checkout is in use: its spawned
/// process or recorded holder is alive, the process listing could not prove
/// the holder gone, an operation of it is unresolved, or it was active in
/// the last half hour. An idle session with no live holder is not: the
/// move's own guarantees (default branch only, strictly behind, no local
/// commits, overlap refusal, compare-and-swap, journal) protect its files.
pub(crate) fn adopted_session_in_use(
    spawned_process_alive: bool,
    holder: crate::session_holder::RecordedHolderLiveness,
    operation_pending: bool,
    last_activity_at: i64,
    now_ms: i64,
) -> Option<&'static str> {
    use crate::session_holder::RecordedHolderLiveness as Holder;
    if spawned_process_alive {
        return Some("spawned_process_alive");
    }
    match holder {
        Holder::Alive => return Some("holder_alive"),
        Holder::Unknown => return Some("holder_unknown"),
        Holder::Gone | Holder::Unbound => {}
    }
    if operation_pending {
        return Some("operation_in_progress");
    }
    if now_ms.saturating_sub(last_activity_at) < ADOPTED_SESSION_ACTIVITY_WINDOW_MS {
        return Some("recent_activity");
    }
    None
}

/// Open sessions whose worktree is this primary checkout.
fn sessions_in_checkout(
    store: &crate::BrokerStore,
    main_root: &Path,
) -> Result<Vec<crate::Session>, crate::BrokerError> {
    let canonical_root = main_root.canonicalize().ok();
    Ok(store
        .live_sessions()?
        .into_iter()
        .filter(|session| !session.status.is_closed())
        .filter(|session| {
            let path = Path::new(&session.worktree_path);
            path == main_root
                || path
                    .canonicalize()
                    .is_ok_and(|canonical| Some(canonical) == canonical_root)
        })
        .collect())
}

/// The first session adopted on this primary checkout that is in use.
/// `Err` when the broker database exists but cannot be read: the caller then
/// cannot rule out an agent working here and must not move it.
pub(super) fn adopted_session_hold(main_root: &Path) -> Result<Option<SessionInUse>, ()> {
    let Ok(db) = crate::broker_db_path(main_root) else {
        return Err(());
    };
    if !db.exists() {
        return Ok(None);
    }
    let store = crate::BrokerStore::open_snapshot_in_repo(main_root).map_err(|_| ())?;
    let sessions = sessions_in_checkout(&store, main_root).map_err(|_| ())?;
    if sessions.is_empty() {
        return Ok(None);
    }
    let pending = store.pending_coordinated_operations().map_err(|_| ())?;
    let now = crate::clock::epoch_ms();
    let mut holders = crate::session_holder::RecordedHolderProcessTable::default();
    for session in sessions {
        let spawned = session.pid.is_some_and(crate::broker::pid_alive);
        let holder =
            crate::session_holder::recorded_holder_liveness(&store, session.id, &mut holders, true)
                .liveness;
        let operation = pending
            .iter()
            .any(|operation| operation.session_id == session.id);
        if let Some(why) =
            adopted_session_in_use(spawned, holder, operation, session.last_activity_at, now)
        {
            return Ok(Some(SessionInUse {
                session_id: session.id,
                why,
                last_activity_at: session.last_activity_at,
            }));
        }
        crate::phase_telemetry::add("main_checkout_idle_session_not_holding", Duration::ZERO);
    }
    Ok(None)
}

/// After the primary checkout advanced from `from` to `to`, tell every open
/// session adopted on it, and move its diff base to `to` when its old base is
/// part of the default branch's history, so the upstream commits are never
/// counted as that session's work.
pub(crate) fn note_adopted_sessions(
    store: &mut crate::BrokerStore,
    checkout: &GitRepo,
    main_root: &Path,
    from: &str,
    to: &str,
) {
    let sessions = match sessions_in_checkout(store, main_root) {
        Ok(sessions) => sessions,
        Err(error) => {
            crate::warn_unrecorded(
                "find sessions adopted on the main checkout",
                Err::<(), _>(error),
            );
            return;
        }
    };
    let quoted_root = crate::broker::shell_quote(&main_root.to_string_lossy());
    for session in sessions {
        let rebasable = match session.diff_base.as_deref() {
            Some(base) => checkout.is_ancestor_checked(base, to).unwrap_or(false),
            None => true,
        };
        let rebased = rebasable
            && match store.set_session_diff_base(session.id, to) {
                Ok(()) => true,
                Err(error) => {
                    crate::warn_unrecorded(
                        "move an adopted session's diff base with the main checkout",
                        Err::<(), _>(error),
                    );
                    false
                }
            };
        let base_note = if rebased {
            format!(
                "Its diff base moved to {to}, so these commits are not counted as this session's work."
            )
        } else {
            "Its diff base is not in the default branch's history and was left as it was; check `broker status --session` before pushing.".to_string()
        };
        let message = format!(
            "The primary checkout this session was adopted on was fast-forwarded from {from} to {to} while the session was idle. Local changes were left as they were. {base_note} See what changed: git -C {quoted_root} log --oneline {from}..{to}"
        );
        crate::warn_unrecorded(
            "note the main-checkout advance to an adopted session",
            store
                .record_automation_note(
                    NOTE_SENDER,
                    session.id,
                    &message,
                    Some(&format!("main-checkout-advance:{from}:{to}")),
                )
                .map(|_| ()),
        );
        crate::phase_telemetry::add("main_checkout_adopted_session_noted", Duration::ZERO);
    }
}
