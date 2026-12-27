//! Meta keys and bounds of parking.

use super::*;

/// Meta key: parked sessions (JSON: session id to [`ParkedCheckout`]).
pub(crate) const CHECKOUT_PARKED_KEY: &str = "checkout_park.parked";

/// Meta key: sessions refused for a reason that lasts (JSON: session id to
/// `[last_activity_at, refused_at_ms]`); not examined again for
/// [`PARK_REFUSAL_BACKOFF_MS`] unless their activity moves, so the same
/// refused sessions cannot take every pass.
pub(super) const CHECKOUT_PARK_REFUSED_KEY: &str = "checkout_park.refused";

/// Meta key: the sessions in [`CHECKOUT_PARK_REFUSED_KEY`] whose refusal is
/// the report-only `would_park_dirty` (JSON: list of session ids). The
/// refusal record carries no reason, so this is what lets turning
/// [`PARK_DIRTY_ENABLED_KEY`] on end those refusals at once. A refusal
/// written before this record existed has no entry and ends with its back-off.
pub(super) const CHECKOUT_PARK_REPORT_ONLY_KEY: &str = "checkout_park.refused_report_only";

/// Parks per pass, at most.
pub(crate) const PARKS_PER_PASS: usize = 10;

/// Sessions examined per pass, at most (each may ask the remote once).
pub(super) const EXAMINED_PER_PASS: usize = 40;

/// How long a lasting refusal keeps a session from being examined again.
pub(super) const PARK_REFUSAL_BACKOFF_MS: i64 = 2 * 3_600_000;

/// Remembered records at most; the lowest ids go first.
pub(super) const PARK_MEMO_MAX: usize = 16_384;

/// The longest one checkout may take to judge and move.
pub(super) const PARK_CHECKOUT_BUDGET: Duration = Duration::from_secs(20);

/// The budget of the claimed half of a park (the identity proof, the
/// re-checks, the reflog pins and the move into the trash), given afresh
/// after the verdict: the verdict, the remote listing and the pass's own
/// share can leave nothing of the run's deadline, and Git calls under a
/// spent deadline stop at once ("stopped at its limit"), so the pins refused
/// the move on every checkout that passed its verdict.
pub(super) const PARK_MOVE_BUDGET: Duration = Duration::from_secs(30);

/// The budget of a park's snapshot, given afresh after the verdict and not
/// derived from the pass's share of the run: half of what the share left
/// (7 to 8 s on the busiest repository) ended every snapshot of a checkout on
/// an external disk at its deadline (`checkout_snapshot_failed_deadline`), so
/// nothing ever parked. Retirement's snapshots there took 5 s at the median
/// and 23 s at the worst; 60 s is more than twice that worst case and half of
/// [`super::snapshot::SNAPSHOT_BUDGET`], the most any snapshot may take. A
/// snapshot that completes is kept and reused (`checkout_snapshot_reused`) by
/// the next attempt, so even a park that refuses afterwards costs little the
/// second time. Bounded by [`ParkReport::more_remaining`]: a pass ends after
/// the first snapshot that needed more than the pass's share.
pub(super) const PARK_SNAPSHOT_BUDGET: Duration = Duration::from_secs(60);

/// How long a session must have been stale or idle before a checkout that
/// may hold unsaved work is parked: the retirement deadline's three days.
pub(crate) const PARK_IDLE_AFTER_MS: i64 = super::super::retire_deadline::FORCE_AFTER_MS;

/// Whether a checkout holding unsaved work (a snapshot with more than its
/// HEAD, or a HEAD off the session branch) is parked, when
/// [`PARK_DIRTY_ENABLED_KEY`] says nothing. On since the report-only counter
/// never fired on the busiest repository; `false` in the meta key returns to
/// report-only.
pub(crate) const PARK_DIRTY_ENABLED_DEFAULT: bool = true;

/// Meta key overriding [`PARK_DIRTY_ENABLED_DEFAULT`] (`true` or `false`).
pub(crate) const PARK_DIRTY_ENABLED_KEY: &str = "checkout_park.dirty_enabled";

/// The fingerprint of the note left for a parked session.
pub(crate) const PARK_NOTE_FINGERPRINT: &str = "checkout-parked";
