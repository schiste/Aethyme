//! Scheduling a refresh.

use super::*;

/// `broker status` noticing a stale binding on `record`: when its recorded
/// runtime is gone or no longer current and `running()` (asked only then)
/// names the installation's current router, take the service's installer
/// claim without waiting (so concurrent callers start at most one), re-read
/// the receipt under it, honour the backoff, write the receipt and `start`
/// one background refresh. Files, selector links and one lock; launchd is
/// asked by the refresh, which repeats every proof under the claim. Prints
/// nothing and counts nothing: the caller counts the returned outcome.
pub(super) fn schedule_refresh_with(
    record: &InstallationRecord,
    binding: RuntimeBinding,
    uid: u32,
    running: impl FnOnce() -> Result<PathBuf, ServiceCheck>,
    now_unix_ms: u64,
    start: impl FnOnce(&Path) -> io::Result<()>,
) -> ServiceCheck {
    let _span = crate::phase_telemetry::span("gc_service_refresh_schedule");
    if !record.exists() {
        return ServiceCheck::NotInstalled;
    }
    if record.plan_bytes.is_none() || !record.unit_present {
        return ServiceCheck::RecordIncomplete;
    }
    let (Some(_), Some(managed_root)) = (record.router.as_deref(), record.managed_root.as_deref())
    else {
        return ServiceCheck::RecordIncomplete;
    };
    match binding {
        RuntimeBinding::Current if !record_unit_template_outdated(record) => {
            return ServiceCheck::BindingCurrent;
        }
        RuntimeBinding::Current => {}
        RuntimeBinding::Unknown => return ServiceCheck::BindingUnknown,
        RuntimeBinding::Stale | RuntimeBinding::Gone => {}
    }
    let running = match running() {
        Ok(running) => running,
        Err(check) => return check,
    };
    if !running_is_current_selection(&running, managed_root) {
        return ServiceCheck::NotCurrentRouter;
    }
    let claim = match crate::pr_watch_service_install::claim_installer(&record.directory, uid) {
        Ok(claim) => claim,
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            return ServiceCheck::Refresh(ScheduledRefresh::Contended);
        }
        Err(_) => return ServiceCheck::Refresh(ScheduledRefresh::LockUnavailable),
    };
    let bundle = current_bundle(managed_root);
    let previous = read_bounded_json(&record.directory.join(SCHEDULED_REFRESH_RECEIPT), uid);
    // A receipt from the future (a clock that moved back) has expired.
    let previous_at = previous
        .as_ref()
        .and_then(|value| value.get("observed_at_unix_ms").and_then(Value::as_u64))
        .filter(|at| *at <= now_unix_ms);
    let same_bundle = previous
        .as_ref()
        .and_then(|value| value.get("current_bundle").and_then(Value::as_str))
        == bundle.as_deref();
    // Attempts so far that left the binding stale for this current bundle.
    let failed_attempts = match (&previous, same_bundle) {
        (Some(value), true) => value.get("attempts").and_then(Value::as_u64).unwrap_or(1),
        _ => 0,
    };
    let refreshed_at = read_bounded_json(&record.directory.join("last-refresh.json"), uid)
        .and_then(|value| value.get("observed_at_unix_ms").and_then(Value::as_u64))
        .filter(|at| *at <= now_unix_ms);
    let last = if same_bundle { previous_at } else { None }.max(refreshed_at);
    let wait = scheduled_refresh_backoff_ms(failed_attempts.saturating_sub(1));
    if last.is_some_and(|at| now_unix_ms.saturating_sub(at) < wait) {
        return ServiceCheck::Refresh(ScheduledRefresh::BackingOff);
    }
    // The receipt goes first: without it nothing bounds the next start.
    let receipt = json!({
        "schema": SCHEDULED_REFRESH_SCHEMA,
        "repository_uuid": record.directory.file_name().and_then(|name| name.to_str()),
        "observed_at_unix_ms": now_unix_ms,
        "current_bundle": bundle,
        "attempts": failed_attempts.saturating_add(1),
    });
    let written = serde_json::to_vec(&receipt)
        .map_err(io::Error::other)
        .and_then(|bytes| {
            write_bounded_receipt(&record.directory, SCHEDULED_REFRESH_RECEIPT, &bytes)
        });
    // The receipt bounds the next start; the child takes the claim itself.
    drop(claim);
    if written.is_err() {
        return ServiceCheck::Refresh(ScheduledRefresh::ReceiptUnwritable);
    }
    match start(running.as_path()) {
        Ok(()) => ServiceCheck::Refresh(ScheduledRefresh::Started),
        Err(_) => ServiceCheck::Refresh(ScheduledRefresh::StartFailed),
    }
}
