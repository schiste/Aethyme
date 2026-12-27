//! Stopping, handoff, sync status and export.

use super::*;

pub(in super::super) fn stop(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(rest, &["--epoch", "--reason"], &[])?;
    let expected = flags.one("--epoch")?;
    let reason = flags.one("--reason")?;
    parse_record(expected)?;
    if reason.trim().is_empty() {
        return Err(Failure::usage("--reason must be nonempty"));
    }
    let mut store = open(root)?;
    let witness = authority::status(&store).map_err(authority_error)?;
    if witness.epoch.as_str() != expected {
        return Err(Failure::refused(
            "stale_epoch",
            "observed epoch changed",
            "inspect authority status and reconcile before stopping",
        ));
    }
    let frozen = authority::freeze(&mut store, &witness.epoch, reason).map_err(authority_error)?;
    Ok((
        json!({"schema":"aethyme.collab-stop/experimental-v0","witness":frozen,"live_effects":"unknown","processes_cancelled":false}),
        "Local ingress frozen; running and external effects require reconciliation\n".into(),
    ))
}

pub(in super::super) fn handoff_show(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(rest, &["--id"], &[])?;
    let id = parse_record(flags.one("--id")?)?;
    let store = open(root)?;
    let view = handoff::show(&store, &id).map_err(|e| {
        Failure::domain(
            if matches!(e, handoff::HandoffError::Missing) {
                "handoff_missing"
            } else {
                "failed"
            },
            e.to_string(),
        )
    })?;
    Ok(handoff_observation(view))
}

pub(super) fn handoff_observation(view: handoff::HandoffView) -> Output {
    (
        json!({"schema":"aethyme.collab-handoff-show/experimental-v0","id":view.id.as_str(),"request":view.request,"state":view.state,"receipt":view.receipt.map(|r|r.to_string()),"historical_only":true,"grants_agent_authority":false}),
        "Retained handoff observation; no current agent authority\n".into(),
    )
}

pub(in super::super) fn sync_status(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    if !rest.is_empty() {
        return Err(Failure::usage("sync status takes no argument flags"));
    }
    let snapshot = observe(root)?;
    let mut counts = serde_json::Map::new();
    for table in [
        "local_exchange_bindings",
        "local_exchange_messages",
        "local_exchange_events",
        "local_exchange_streams",
    ] {
        require_table(&snapshot, table)?;
        let count: i64 = snapshot
            .connection()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .map_err(sqlite)?;
        counts.insert(table.into(), json!(count));
    }
    Ok((
        json!({"schema":"aethyme.collab-sync-status/experimental-v0","local_bookkeeping":counts,"remote_delivery_confirmed":false,"source_retention_promised":false}),
        "Local exchange bookkeeping; no remote delivery or source promise\n".into(),
    ))
}
