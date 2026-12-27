//! The per-session guard of a mutating command.

use super::*;

/// Commands that act for a session, and so must come from its holder (#393).
pub(super) const HOLDER_GUARDED: &[&str] = &[
    "advance",
    "submit",
    "push",
    "sync",
    "train",
    "finish",
    "close",
    "git",
    "gh",
    "commit",
    "review-thread",
    "heartbeat",
    "task",
];

pub(super) struct SessionOperationContext {
    pub(super) main_root: std::path::PathBuf,
    pub(super) session_id: i64,
    pub(super) session_open: bool,
    /// For a session read only: the latest holder binding, read from the
    /// snapshot the guard was revalidated against, so counting a read the
    /// task lease used to refuse needs no store open of its own.
    pub(super) read_holder_event: Option<crate::Event>,
    pub(super) _guard: crate::file_lock::SessionOperationGuard,
}

/// Acquire a shared per-session guard before any mutating broker open can run
/// maintenance. Explicit IDs are checked against a read-only snapshot. With
/// no ID, only the exact current registered worktree is eligible; no arbitrary
/// path or parent-directory inference is used. `finish` may inspect a closed
/// row under the same guard to preserve its idempotent recovery path; new work
/// remains refused for every other command.
pub(super) fn acquire_session_operation_context(
    parsed: &Parsed,
    allow_closed: bool,
    read_holder: bool,
) -> Result<Option<SessionOperationContext>, UsageError> {
    if parsed.read_only_snapshot {
        return Ok(None);
    }
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(_) if parsed.session.is_none() => return Ok(None),
        Err(error) => {
            return Err(UsageError::Message(format!(
                "cannot resolve the current checkout for session guard: {error}"
            )));
        }
    };
    let checkout = match crate::GitRepo::discover(&cwd) {
        Ok(checkout) => checkout,
        Err(_) if parsed.session.is_none() => return Ok(None),
        Err(error) => {
            return Err(UsageError::Message(format!(
                "cannot resolve the repository for session guard: {error}"
            )));
        }
    };
    let main_root = match checkout.main_root() {
        Ok(main_root) => main_root,
        Err(_) if parsed.session.is_none() => return Ok(None),
        Err(error) => {
            return Err(UsageError::Message(format!(
                "cannot resolve the primary repository for session guard: {error}"
            )));
        }
    };
    if parsed.session.is_none() && checkout.root() == main_root {
        return Ok(None);
    }
    if !main_root.join(crate::BROKER_DB_RELPATH).is_file() {
        return Ok(None);
    }
    let store = crate::BrokerStore::open_snapshot_in_repo(&main_root)?;
    let session_id = match parsed.session {
        Some(session_id) => session_id,
        None => match store.session_for_worktree(checkout.root().to_string_lossy().as_ref())? {
            Some(session) => session.id,
            None => {
                // Closed sessions do not resolve from their checkout. When the
                // broker closed this one itself, say so; the command goes on.
                if let Some(notice) = crate::session_auto_close::closed_checkout_notice(
                    &store,
                    checkout.root().to_string_lossy().as_ref(),
                ) {
                    eprintln!("note: {notice}");
                }
                return Ok(None);
            }
        },
    };
    match store.session(session_id) {
        Ok(_) => {}
        Err(crate::BrokerError::SessionNotFound(_)) => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let guard = crate::file_lock::try_acquire_session_operation_guard(
        &main_root,
        session_id,
        crate::file_lock::SessionOperationLockMode::Shared,
    )?
    .ok_or_else(|| {
        UsageError::Message(format!(
            "session {session_id} is being retired; retry this command after maintenance finishes"
        ))
    })?;
    // Retirement may win after the read-only lookup but before the shared
    // guard is acquired. Revalidate the row while holding the guard so a
    // stale explicit ID cannot start work on a session that has already
    // crossed its retirement CAS.
    let current_store = crate::BrokerStore::open_snapshot_in_repo(&main_root)?;
    let current = current_store
        .session(session_id)
        .map_err(|error| match error {
            crate::BrokerError::SessionNotFound(_) => UsageError::Message(format!(
                "session {session_id} was retired before this command could start"
            )),
            other => other.into(),
        })?;
    let session_open =
        current.cleanup_state == crate::SessionCleanupState::Open && !current.status.is_closed();
    if !session_open && !allow_closed {
        // Names an automatic close and how to continue, when the broker
        // closed the session itself.
        return Err(UsageError::Message(
            crate::session_auto_close::closed_session_refusal(&current_store, session_id),
        ));
    }
    if parsed.session.is_none() {
        let checkout_root = checkout.root().to_string_lossy().into_owned();
        let current_binding = current_store.session_for_worktree(&checkout_root)?;
        if current_binding.as_ref().map(|session| session.id) != Some(session_id)
            || current.worktree_path != checkout_root
        {
            return Err(UsageError::Message(
                "the current checkout stopped resolving to the same open broker session while acquiring its operation guard".into(),
            ));
        }
    }
    let read_holder_event = if read_holder && session_open {
        current_store
            .latest_session_holder_event(session_id)
            .ok()
            .flatten()
    } else {
        None
    };
    Ok(Some(SessionOperationContext {
        main_root,
        session_id,
        session_open,
        read_holder_event,
        _guard: guard,
    }))
}
