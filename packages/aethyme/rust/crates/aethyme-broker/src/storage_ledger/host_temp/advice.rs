//! The advice about large temporary roots.

use super::*;

/// `storage.host-temp-large`: a host temp folder holds more than its
/// threshold (bytes or entries), or the volume holding a sizeable one is
/// below its free-space floor. Reads only; nothing here deletes.
pub fn advice(reading: &Reading, budgets: &Budgets, now: u64) -> Option<crate::StatusAdvice> {
    if reading.updated_at_ms == 0
        || reading.updated_at_ms > now.saturating_add(duration_ms(REFRESH_EVERY))
        || now.saturating_sub(reading.updated_at_ms) > duration_ms(STALE_AFTER)
    {
        return None;
    }
    let mut short_volume = false;
    let mut evidence = Vec::new();
    for root in &reading.roots {
        let large = root.bytes >= budgets.host_temp_advice_bytes
            || root.entries >= budgets.host_temp_advice_entries;
        let short = root.bytes >= SHORT_VOLUME_MIN_BYTES
            && root
                .free_bytes
                .is_some_and(|free| free < budgets.host_temp_free_floor_bytes);
        if !large && !short {
            continue;
        }
        short_volume |= short;
        let at_least = if root.partial { "at least " } else { "" };
        let growth = reading
            .growth(root.kind, now)
            .filter(|(bytes, _)| *bytes > 0)
            .map(|(bytes, hours)| {
                format!(
                    ", up {} in {hours} h",
                    human(u64::try_from(bytes).unwrap_or(0))
                )
            })
            .unwrap_or_default();
        evidence.push(format!(
            "{} holds {at_least}{} in {}{} entries{growth}; its volume has {} free",
            root.kind.label(),
            human(root.bytes),
            root.entries,
            if root.entries_capped { "+" } else { "" },
            root.free_bytes.map_or_else(|| "unknown".to_string(), human),
        ));
    }
    if evidence.is_empty() {
        return None;
    }
    Some(crate::StatusAdvice {
        id: "storage.host-temp-large",
        severity: if short_volume {
            crate::StatusAdviceSeverity::Warning
        } else {
            crate::StatusAdviceSeverity::Notice
        },
        reason: "a host temp folder is large or its volume is short of space; Aethyme did not create these entries and never deletes them. Session work belongs in the session scratch ($AETHYME_SESSION_SCRATCH_DIR, or $TMPDIR inside a broker-run command), which goes with the session; nothing removes what is written to /tmp by name",
        summary: format!(
            "{} host temp folder(s) large or on a volume short of space",
            evidence.len()
        ),
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands: vec!["aethyme storage status".into()],
    })
}
