//! Classing a scratch record and the signals a pass may clear.

use super::*;

pub(super) fn classify_budget() -> Duration {
    #[cfg(test)]
    if let Some(budget) = CLASSIFY_BUDGET_FOR_TEST.with(std::cell::Cell::get) {
        return budget;
    }
    SCRATCH_CLASSIFY_BUDGET
}

/// The class of `record` given its session's status (`Ok(None)`: no such
/// session; `Err`: the store could not answer).
pub(super) fn record_class(
    record: &ScratchRecord,
    status: Result<Option<crate::SessionStatus>, ()>,
) -> RecordClass {
    if record.superseded {
        return RecordClass::Retire;
    }
    match status {
        Ok(Some(status)) if !status.is_closed() => RecordClass::Open,
        Ok(_) => RecordClass::Retire,
        Err(()) => RecordClass::Unknown,
    }
}

/// The finished-run signals of one pool's container a pass may clear: a
/// signal whose record was stored as due, or whose record this pass knows is
/// not open (retired), or one whose scratch entry is not in the container at
/// all (an orphan). A signal of a record this pass did not read (created
/// since) or could not classify stays for the next pass.
pub(super) fn signals_to_clear(
    pool: &Path,
    listing: &crate::session_scratch::ContainerListing,
    due: &std::collections::BTreeSet<String>,
    class_of: impl Fn(&str) -> Option<RecordClass>,
) -> Vec<String> {
    listing
        .signals
        .iter()
        .filter(|entry| {
            let key = pool
                .join(crate::session_scratch::SCRATCH_CONTAINER)
                .join(entry)
                .to_string_lossy()
                .into_owned();
            due.contains(&key)
                || class_of(&key) == Some(RecordClass::Retire)
                || (class_of(&key).is_none() && !listing.entries.contains(*entry))
        })
        .cloned()
        .collect()
}

/// Whether a full listing lap is due at `now_ms`, the last one having
/// started at `started_ms` (a clock that went back starts one too).
pub(super) fn full_listing_due(started_ms: Option<i64>, now_ms: i64) -> bool {
    started_ms.is_none_or(|started| {
        now_ms < started || now_ms - started >= SCRATCH_FULL_LISTING_INTERVAL_MS
    })
}
