//! Meta keys under which retirement keeps its state.

use super::*;

/// Meta key: when the retirement lane is next due (epoch ms). Absent means
/// due, so a repository's existing leftovers are judged on the first run.
pub(crate) const CHECKOUT_RETIREMENT_DUE_KEY: &str = "checkout_retirement.due_at_ms";

/// Meta key: the last session id the backlog sweep judged.
pub(super) const CHECKOUT_RETIREMENT_CURSOR_KEY: &str = "checkout_retirement.cursor";

/// Meta key: the last cleaned session id the leftover-folder lap judged.
pub(super) const CHECKOUT_RETIREMENT_CLEANED_CURSOR_KEY: &str =
    "checkout_retirement.cleaned_cursor";

/// Meta key: the trash entries this repository recorded when it moved a
/// checkout in (JSON: trash directory, then entry name, then device, inode,
/// session, failed deletions and whether the rename is still unconfirmed).
/// The deleter deletes nothing else. Every change is a compare-and-set.
pub(crate) const CHECKOUT_RETIREMENT_TRASH_ROWS_KEY: &str = "checkout_retirement.trash_rows";

/// Meta key: progress of the last runs, for `broker status` (JSON).
pub(crate) const CHECKOUT_RETIREMENT_PROGRESS_KEY: &str = "checkout_retirement.progress";

/// Meta key: sessions whose recovery archive would exceed the cap (JSON
/// array of session ids).
pub(crate) const CHECKOUT_RETIREMENT_TOO_LARGE_KEY: &str = "checkout_retirement.archive_too_large";

/// Meta key: sessions kept because a merge, rebase, cherry-pick, revert or
/// bisect is in progress or the index holds unmerged entries (JSON array).
pub(crate) const CHECKOUT_RETIREMENT_IN_PROGRESS_KEY: &str =
    "checkout_retirement.operation_in_progress";

/// Meta key: remembered keeps (JSON: session id to key, reason, time and
/// attempts), so a kept checkout is not re-planned every lap.
pub(crate) const CHECKOUT_RETIREMENT_KEEPS_KEY: &str = "checkout_retirement.keeps";

/// The decision a remembered keep was made by. A keep records a verdict of
/// the retirement decision as it stood: one recorded by an older decision is
/// discarded on read and the checkout is judged afresh. A record without this
/// field (version 0) predates phase 2b: it was written by 0.8.217 (phase 2)
/// or by the pre-phase-2 chain of plan, archive and orphan proofs. Raise this
/// when the decision changes what a reason means.
pub(crate) const KEEP_DECISION_VERSION: u32 = 2;

/// Meta key: when a retirement judgement or park pass last stood down
/// because this process is sandboxed (epoch ms), shown by `broker status`
/// until a pass that is not sandboxed runs.
pub(crate) const CHECKOUT_RETIREMENT_SANDBOXED_KEY: &str = "checkout_retirement.sandboxed_at_ms";

/// Meta key: when a lap that was not sandboxed last ran (epoch ms), written
/// at most every [`UNSANDBOXED_LAP_RECORD_GAP_MS`]; `broker status` judges
/// how stale the sandboxed stand-down is by it.
pub(crate) const CHECKOUT_RETIREMENT_UNSANDBOXED_LAP_KEY: &str =
    "checkout_retirement.unsandboxed_lap_ms";

pub(super) const UNSANDBOXED_LAP_RECORD_GAP_MS: i64 = 10 * 60 * 1_000;

/// Meta key: sessions whose checkout the broker confirmed moved into the
/// trash (JSON array), kept after the entry is deleted until the session is
/// recorded as cleaned: the tombstone that lets a lost cleaned record be
/// reconciled.
pub(crate) const CHECKOUT_RETIREMENT_TRASHED_SESSIONS_KEY: &str =
    "checkout_retirement.trashed_sessions";

/// The sessions recorded in [`CHECKOUT_RETIREMENT_TRASHED_SESSIONS_KEY`]:
/// their checkout was moved into the trash. `None` when the record cannot be
/// read or parsed.
pub(crate) fn retirement_trashed_session_ids_in(
    store: &crate::BrokerStore,
) -> Option<std::collections::BTreeSet<i64>> {
    match store
        .meta_get(CHECKOUT_RETIREMENT_TRASHED_SESSIONS_KEY)
        .ok()?
    {
        None => Some(std::collections::BTreeSet::new()),
        Some(value) => serde_json::from_str(&value).ok(),
    }
}

/// Meta key: the last pin `prune_retired_pins` checked (its cursor).
pub(super) const CHECKOUT_RETIREMENT_PIN_CURSOR_KEY: &str = "checkout_retirement.pin_cursor";

/// Meta key: sessions whose checkout was retired through a recovery
/// archive (written before snapshots; nothing is added any more), with that archive (JSON: session id to its path); see
/// `Broker::lookup_recovery_archive`.
pub(crate) const ARCHIVED_SESSIONS_KEY: &str = "checkout_retirement.archived_sessions";

/// Meta key: closed or cleaned sessions last kept as superseded at their
/// path, with the row that superseded them (JSON: session id to that id).
pub(crate) const CHECKOUT_RETIREMENT_SUPERSEDED_KEY: &str = "checkout_retirement.superseded";

/// When pins were last expired (epoch ms).
pub(super) const CHECKOUT_RETIREMENT_PINS_PRUNED_AT_KEY: &str =
    "checkout_retirement.pins_pruned_at_ms";

/// When idle lane lock files were last reaped (epoch ms).
pub(super) const CHECKOUT_LANE_LOCK_REAPED_AT_KEY: &str =
    "checkout_retirement.lane_locks_reaped_at_ms";
