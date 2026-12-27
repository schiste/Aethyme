//! The `gc trash` command and draining it.

use super::*;

/// Default and largest `gc trash drain --max-minutes`.
const GC_TRASH_DRAIN_DEFAULT_MINUTES: u32 = 20;

const GC_TRASH_DRAIN_MAX_MINUTES: u32 = 60;

/// `gc trash drain`: run the trash catch-up lane now, in the foreground.
pub(super) fn run_gc_trash(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.len() != 2 || parsed.positional[1] != "drain" {
        return Err(UsageError::Message(
            "gc trash accepts `drain [--max-minutes <n>] [--json]`".into(),
        ));
    }
    let minutes = parsed.max_minutes.unwrap_or(GC_TRASH_DRAIN_DEFAULT_MINUTES);
    if minutes == 0 || minutes > GC_TRASH_DRAIN_MAX_MINUTES {
        return Err(UsageError::Message(format!(
            "--max-minutes must be between 1 and {GC_TRASH_DRAIN_MAX_MINUTES}"
        )));
    }
    let broker = open_broker(false)?;
    let host_dir = crate::host_state::resolve_host_state_dir().map(|(dir, _)| dir);
    let outcome = gc_trash_drain(
        &broker,
        host_dir.as_deref(),
        std::time::Duration::from_secs(u64::from(minutes) * 60),
        crate::checkout_trash::sample_host_pressure,
    )?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&outcome)?);
    } else {
        out!(
            "Checkout trash drain: {} entr(y/ies) removed ({} files, {} files/s over {} lap(s)); ended: {}.",
            outcome["entries_removed"],
            outcome["unlinks"],
            outcome["files_per_second"],
            outcome["laps"],
            outcome["end_reason"].as_str().unwrap_or("unknown"),
        );
        out!(
            "  remaining: {} entr(y/ies){}",
            outcome["entries_remaining"],
            outcome["oldest_remaining_age_hours"]
                .as_u64()
                .map(|hours| format!(", the oldest moved in {hours} hour(s) ago"))
                .unwrap_or_default()
        );
    }
    Ok(())
}

/// The lane `gc trash drain` runs, and what it reports; a refusal when
/// another catch-up lane is live on this host and this repository has
/// something to delete.
pub(super) fn gc_trash_drain(
    broker: &Broker,
    host_dir: Option<&std::path::Path>,
    total: std::time::Duration,
    sample: fn() -> crate::checkout_trash::HostPressure,
) -> Result<serde_json::Value, UsageError> {
    let Some(host_dir) = host_dir else {
        return Err(UsageError::Message(
            "gc trash drain needs the host state directory, which could not be resolved".into(),
        ));
    };
    let laps = broker.run_checkout_trash_catchup_laps(
        Some(host_dir),
        crate::broker::TrashCatchupBounds {
            total,
            lap_max: crate::checkout_trash::TRASH_CATCHUP_MAX,
            max_laps: crate::broker::TRASH_CATCHUP_MAX_LAPS,
            until_empty: true,
            // The operator is told at once that another lane runs.
            lane_retry: None,
        },
        sample,
    );
    let lane_busy = laps
        .first()
        .is_some_and(|lap| lap.end == crate::broker::TrashCatchupEnd::LaneBusy);
    // With nothing to delete the other lane is not in the way: a caller that
    // tries a refused drain again must not do so for an empty trash.
    if lane_busy
        && broker
            .checkout_trash_deletable_backlog(&broker.checkout_trash_rows())
            .entries
            > 0
    {
        return Err(UsageError::Message(GC_TRASH_DRAIN_LANE_BUSY.into()));
    }
    let drain_secs: f64 = laps.iter().map(|lap| lap.drain_time.as_secs_f64()).sum();
    let unlinks: usize = laps.iter().map(|lap| lap.unlinks).sum();
    let rows = broker.checkout_trash_rows();
    let remaining = crate::checkout_trash::TrashBacklog::of(&rows);
    // Entries kept because they exist with another identity than recorded:
    // never deleted, not part of `entries_remaining`'s deletable share.
    let identity_changed = broker.checkout_trash_identity_changed();
    let mut identity_changed_by_cause = std::collections::BTreeMap::<&str, usize>::new();
    for (_, _, cause) in &identity_changed {
        *identity_changed_by_cause.entry(cause.as_str()).or_default() += 1;
    }
    // Rows rebound to their trash's new device number after a remount, and
    // rows refused a rebind by cause, over every lap.
    let mut rebind = crate::checkout_trash::RebindTally::default();
    for lap in &laps {
        rebind.merge(&lap.rebind);
    }
    Ok(serde_json::json!({
        "rebound": rebind.rebound,
        "rebind_refused": rebind.refused,
        "end_reason": if lane_busy {
            crate::broker::TrashCatchupEnd::CaughtUp.as_str()
        } else {
            laps.last().map_or("none", |lap| lap.end.as_str())
        },
        "laps": laps.len(),
        "slices": laps.iter().map(|lap| u64::from(lap.slices)).sum::<u64>(),
        "entries_removed": laps.iter().map(|lap| lap.entries_removed).sum::<usize>(),
        "unlinks": unlinks,
        "bytes": laps.iter().map(|lap| lap.bytes).sum::<u64>(),
        "drain_ms": (drain_secs * 1_000.0).round() as u64,
        "files_per_second": if drain_secs > 0.0 {
            (unlinks as f64 / drain_secs).round() as u64
        } else {
            0
        },
        "entries_remaining": rows.values().map(std::collections::BTreeMap::len).sum::<usize>(),
        "entries_deletable_remaining": remaining.entries,
        "identity_changed": identity_changed.len(),
        "identity_changed_by_cause": identity_changed_by_cause,
        "identity_changed_entries": identity_changed
            .iter()
            .take(20)
            .map(|(_, name, cause)| serde_json::json!({"entry": name, "cause": cause.as_str()}))
            .collect::<Vec<_>>(),
        "io_policy": crate::gc::current_io_policy(),
        "oldest_remaining_age_hours": remaining
            .oldest_age_ms(crate::clock::epoch_ms())
            .map(|age| age / 3_600_000),
    }))
}
