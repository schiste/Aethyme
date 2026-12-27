//! What status checks about the service.

use super::*;

/// One `broker status` look at this repository's service, on any platform:
/// read the record once, classify its binding once, decide
/// ([`schedule_refresh_with`]), count the outcome, and return it with the
/// advice for the record (files only, no launchctl; the plan is loaded at
/// most once). `running` is asked only for a stale or gone binding.
/// `outcome_evidence` adds what this look did (started, backing off,
/// contended) to the advice: per-call text, so a revisioned view passes
/// false.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn status_service_check(
    home: &Path,
    uuid: &str,
    uid: u32,
    running: impl FnOnce() -> Result<PathBuf, ServiceCheck>,
    now_unix_ms: u64,
    start: impl FnOnce(&Path) -> io::Result<()>,
    outcome_evidence: bool,
) -> (ServiceCheck, Option<RepairAdvice>) {
    let Ok(record) = read_record(home, uuid, uid) else {
        ServiceCheck::RecordUnreadable.count();
        return (ServiceCheck::RecordUnreadable, None);
    };
    let binding = record_binding(&record);
    let check = schedule_refresh_with(&record, binding, uid, running, now_unix_ms, start);
    check.count();
    let plan = std::cell::OnceCell::new();
    let plan = || {
        plan.get_or_init(|| load(home, uuid).ok().map(|(plan, _)| plan))
            .as_ref()
    };
    let advice = repair_advice_for(&record, binding, uid, now_unix_ms, &plan)
        .or_else(|| plan().and_then(reclaim_advice_for_plan))
        .map(|mut advice| {
            if outcome_evidence && let Some(line) = check.evidence() {
                advice.evidence.push(line.into());
            }
            advice
        });
    (check, advice)
}
