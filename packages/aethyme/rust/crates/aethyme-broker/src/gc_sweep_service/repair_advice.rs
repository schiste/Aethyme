//! Choosing repair advice.

use super::*;

/// What `broker status` should say about this repository's service, from
/// files only (no launchctl): the recorded runtime is gone; a refresh left
/// the record in its archive; or a load was meant and never confirmed.
#[cfg(test)]
pub(super) fn repair_advice(home: &Path, uuid: &str, uid: u32) -> Option<RepairAdvice> {
    let record = read_record(home, uuid, uid).ok()?;
    let plan = load(home, uuid).ok().map(|(plan, _)| plan);
    repair_advice_for(
        &record,
        record_binding(&record),
        uid,
        now_unix_ms().unwrap_or(0),
        &|| plan.as_ref(),
    )
}

/// [`repair_advice`] for a record already read.
pub(super) fn repair_advice_for<'p>(
    record: &InstallationRecord,
    binding: RuntimeBinding,
    uid: u32,
    now_unix_ms: u64,
    plan: &dyn Fn() -> Option<&'p Plan>,
) -> Option<RepairAdvice> {
    if !record.exists() {
        let archive = interrupted_refresh_archive(&record.directory, uid)?;
        return Some(RepairAdvice {
            id: "storage.gc-service-record-interrupted",
            reason: "a refresh archived the scheduled GC service's record, could not publish the new one and could not put the old one back; launchd may still hold the job, but no record remains",
            summary: "this repository's scheduled GC sweep service record was left in its archive by a failed refresh",
            evidence: vec![format!("archived record: {}", archive.display())],
            commands: vec![REFRESH_COMMAND.into()],
        });
    }
    if record.plan_bytes.is_some() && binding == RuntimeBinding::Gone {
        let mut evidence = vec![format!(
            "the recorded runtime {} is no longer installed; launchd cannot start the job",
            record.runtime_version.as_deref().unwrap_or("unknown")
        )];
        if !record.unit_present {
            evidence.push("the unit file is missing too".into());
        }
        if let Some(refresh) = read_bounded_json(&record.directory.join("last-refresh.json"), uid)
            && let Some(outcome) = refresh.get("outcome").and_then(Value::as_str)
        {
            evidence.push(format!("last refresh attempt: {outcome}"));
        }
        return Some(RepairAdvice {
            id: "storage.gc-service-runtime-missing",
            reason: "the scheduled GC sweep service is pinned to one exact runtime, and self-update removed it; launchd cannot start the job, so scheduled sweeps have stopped",
            summary: "this repository's scheduled GC sweep service names a runtime that is no longer installed",
            evidence,
            commands: vec![
                REFRESH_COMMAND.into(),
                "aethyme broker gc service status --json".into(),
            ],
        });
    }
    if record.plan_bytes.is_some() && !record.unit_present {
        return Some(RepairAdvice {
            id: "storage.gc-service-unit-missing",
            reason: "the scheduled GC sweep service has its plan but no unit file, so launchd has nothing to load after a logout or restart; install replaces such a record once launchd confirms the label is not loaded",
            summary: "this repository's scheduled GC sweep service has a plan but no unit file",
            evidence: vec![format!(
                "plan {} for runtime {} is recorded; the unit file is missing",
                record.plan_digest.as_deref().unwrap_or("unreadable"),
                record.runtime_version.as_deref().unwrap_or("unknown")
            )],
            commands: vec![
                "aethyme broker gc service status --json".into(),
                "aethyme broker gc service plan".into(),
            ],
        });
    }
    if let Some(advice) = blocked_tick_advice(record, uid, now_unix_ms, tick_process) {
        return Some(advice);
    }
    if let Some(advice) = refusing_or_stale_advice(record, binding, uid) {
        return Some(advice);
    }
    let plan = plan()?;
    let control = read_control(plan).ok().flatten()?;
    if !load_unconfirmed(&control) {
        return None;
    }
    Some(RepairAdvice {
        id: "storage.gc-service-load-unconfirmed",
        reason: "the scheduled GC sweep service was meant to be loaded, but launchd never confirmed it (a refused or unknown bootstrap); if it is not loaded, scheduled sweeps have stopped",
        summary: "this repository's scheduled GC sweep service was meant to be loaded and launchd did not confirm it",
        evidence: vec![format!(
            "last control: {} {} (scheduler {})",
            control.action, control.operation_result, control.scheduler_state
        )],
        commands: vec![
            "aethyme broker gc service status --json".into(),
            activate_command(&plan.digest),
        ],
    })
}

/// The advice for a recorded service whose runtime is present but no longer
/// the installation's current selection, or whose ticks refuse (the last
/// tick error is newer than the last finished pass). Files and selector
/// links only.
pub(super) fn refusing_or_stale_advice(
    record: &InstallationRecord,
    binding: RuntimeBinding,
    uid: u32,
) -> Option<RepairAdvice> {
    record.plan_bytes.as_ref()?;
    let (last_error_at, last_pass_at) = tick_timestamps(&record.directory, uid);
    let refusing = tick_refusing(last_error_at, last_pass_at);
    if binding != RuntimeBinding::Stale && !refusing {
        return None;
    }
    let mut evidence = Vec::new();
    if binding == RuntimeBinding::Stale {
        evidence.push(format!(
            "the recorded runtime {} is installed but no longer the installation's current one; managed ticks refuse it",
            record.runtime_version.as_deref().unwrap_or("unknown")
        ));
    }
    if refusing
        && let Some(error) = read_bounded_json(&record.directory.join("last-error.json"), uid)
    {
        evidence.push(format!(
            "last tick refused at (ms since epoch) {}: {}",
            last_error_at.unwrap_or(0),
            error
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
        ));
        evidence.push(match last_pass_at {
            Some(at) => format!("last finished pass at (ms since epoch): {at}"),
            None => "no finished pass is recorded for this plan".into(),
        });
    }
    if let Some(refresh) = read_bounded_json(&record.directory.join("last-refresh.json"), uid)
        && let Some(outcome) = refresh.get("outcome").and_then(Value::as_str)
    {
        evidence.push(format!("last refresh attempt: {outcome}"));
    }
    Some(if binding == RuntimeBinding::Stale {
        RepairAdvice {
            id: "storage.gc-service-runtime-stale",
            reason: "the scheduled GC sweep service is pinned to one exact runtime, and an update selected another one; each tick verifies its runtime as the installation's current one and refuses, so scheduled sweeps have stopped",
            summary: "this repository's scheduled GC sweep service is bound to a runtime that is no longer the current one",
            evidence,
            commands: vec![
                REFRESH_COMMAND.into(),
                "aethyme broker gc service status --json".into(),
            ],
        }
    } else {
        RepairAdvice {
            id: "storage.gc-service-ticks-refusing",
            reason: "the scheduled GC sweep service's last tick refused before sweeping and no pass has finished since, so scheduled sweeps have stopped",
            summary: "this repository's scheduled GC sweep service refuses its ticks",
            evidence,
            commands: vec![
                REFRESH_COMMAND.into(),
                "aethyme broker gc service status --json".into(),
            ],
        }
    })
}
