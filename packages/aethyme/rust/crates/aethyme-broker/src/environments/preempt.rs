//! Capacity preemption (#1215): when a `park_lru` pool is full, park the
//! least-recently-active environments instead of waiting.
//!
//! Rules, all hard:
//!
//! - **All or nothing.** Victims are parked only if together they free the
//!   whole shortfall; otherwise nothing is parked and the request waits or
//!   times out exactly as with `preempt = "none"`. Preempters of one pool are
//!   serialised by an exclusive host lease, and the shortfall is computed
//!   under it, so two requesters never count the same victim. A victim that
//!   is busy with another operation, or became pinned or busy since it was
//!   chosen, is skipped for the next candidate, never fails the request.
//!   Freed units are not reserved for the requester: another waiter on the
//!   pool may take them first, and the requester then waits as usual.
//! - **Never** a victim: a pinned environment, one with a live busy marker
//!   (`env exec` running), a shared (ref-owned) environment, one not
//!   `active`, one active for less than the pool's `min_active_seconds`,
//!   or one with a higher `priority` than the requester.
//! - **Only parks**, never destroys, and only within the same lease pool:
//!   repository pools never preempt across repositories; a host pool may.
//! - **Recorded** on both sides: a victim's park transition carries the
//!   beneficiary as actor, its `preempted` note names the beneficiary and the
//!   shortfall, and the beneficiary gets a note listing its victims and
//!   whether the shortfall was met. Every repository involved (each victim's
//!   and the beneficiary's) also gets one `environment.preempted` broker
//!   event, so a victim's owning session sees it in its own repository.
//!
//! Admission itself is unchanged; this runs before it.

use std::time::Duration;

mod eviction;
mod make_room;
mod pool;

/// The broker event kind a preemption appends to each repository involved.
pub const PREEMPTED_EVENT: &str = "environment.preempted";

/// How long a requester waits for another preempter of its pool.
const POOL_LOCK_WAIT: Duration = Duration::from_secs(60);
