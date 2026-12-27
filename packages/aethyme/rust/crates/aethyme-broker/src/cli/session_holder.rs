//! Which process may act for a session.

use super::*;

/// Before an opted-in session starts a command outside the known durable-child
/// protocols, remove its finite lease while the shared session guard is held.
/// This keeps the existing live-process protection authoritative for that
/// session until a guarded command explicitly upgrades it again.
pub(super) fn downgrade_unsupported_session_operation(
    context: Option<&SessionOperationContext>,
) -> Result<(), UsageError> {
    let Some(context) = context else {
        return Ok(());
    };
    let caller = match crate::session_holder::caller() {
        crate::session_holder::Caller::Agent(caller) => Some(caller),
        crate::session_holder::Caller::Unidentified => None,
    };
    let mut store = crate::BrokerStore::open_in_repo(&context.main_root)?;
    match store.downgrade_session_task_lease_for_holder(
        context.session_id,
        caller.as_ref(),
        crate::clock::epoch_ms(),
    )? {
        crate::session_holder::TaskLeaseDowngrade::NotFinite
        | crate::session_holder::TaskLeaseDowngrade::Downgraded => Ok(()),
        crate::session_holder::TaskLeaseDowngrade::NotHolder => Err(UsageError::Message(
            crate::lease_wording::task_lease_holder_refusal(context.session_id),
        )),
    }
}

/// Refuse a command for a session that another live agent process holds,
/// unless `--take-over`. Anything this check cannot establish -- no broker
/// database, no such session, no `ps`, an unidentified caller -- lets the
/// command through to fail or succeed on its own terms.
pub(super) fn admit_session_holder(subcommand: &str, parsed: &Parsed) -> Result<(), UsageError> {
    if parsed.read_only_snapshot || !HOLDER_GUARDED.contains(&subcommand) {
        return Ok(());
    }
    let Ok(cwd) = std::env::current_dir() else {
        return Ok(());
    };
    let Ok(checkout) = crate::GitRepo::discover(&cwd) else {
        return Ok(());
    };
    let Ok(main_root) = checkout.main_root() else {
        return Ok(());
    };
    if !main_root.join(crate::BROKER_DB_RELPATH).is_file() {
        return Ok(());
    }
    let mut store = crate::BrokerStore::open_in_repo(&main_root)?;
    let session_id = match parsed.session {
        Some(id) => id,
        None => match store.session_for_worktree(checkout.root().to_string_lossy().as_ref())? {
            Some(session) => session.id,
            None => return Ok(()),
        },
    };
    if store.session(session_id).is_err() {
        return Ok(());
    }
    admit_caller(&mut store, session_id, parsed.take_over)
}

/// [`admit_session_holder`] for a resolved session, reporting a transfer.
pub(super) fn admit_caller(
    store: &mut crate::BrokerStore,
    session_id: i64,
    take_over: bool,
) -> Result<(), UsageError> {
    use crate::session_holder::{HolderCheck, ProcessTable, caller_in, reason};
    let Some(table) = ProcessTable::snapshot() else {
        return Ok(());
    };
    let caller = caller_in(
        &table,
        std::env::var(crate::session_holder::AGENT_PID_ENV)
            .ok()
            .as_deref(),
    );
    match crate::session_holder::admit(store, session_id, &caller, &table, take_over)? {
        HolderCheck::Bound {
            reason: why @ (reason::TAKE_OVER | reason::HOLDER_GONE),
        } => {
            eprintln!(
                "note: session {session_id} is now held by this agent ({})",
                if why == reason::TAKE_OVER {
                    "taken over from a live holder"
                } else {
                    "its previous holder is no longer running"
                }
            );
        }
        HolderCheck::UnknownBinding => {
            return Err(UsageError::Message(format!(
                "session {session_id} has unreadable holder metadata; refusing to replace its process-lifetime protection"
            )));
        }
        HolderCheck::Held | HolderCheck::Bound { .. } | HolderCheck::Unidentified => {}
    }
    Ok(())
}

/// Record the calling agent as the holder of a session it just started or
/// adopted, and the installed build that ran it. Best effort: the session
/// exists either way.
pub(super) fn bind_caller_as_holder(store: &mut crate::BrokerStore, session_id: i64) {
    let caller = crate::session_holder::caller();
    if let Err(error) = crate::session_holder::bind(
        store,
        session_id,
        &caller,
        crate::session_holder::reason::REGISTERED,
    ) {
        eprintln!("warning: could not record session {session_id}'s holder: {error}");
    }
    // #293: the build that started or adopted the session, so a later swap
    // of the installed pair is reported instead of passing silently.
    crate::install_replacement::record(store, session_id);
}
