//! The checkout retirement lane process (`broker gc __retire-lane <root>`).
//!
//! The worker starts one per repository while closed checkouts wait. It
//! works through the closed backlog continuously instead of a lap that
//! shares the worker's 180 s window. It runs at normal disk priority with
//! reduced CPU priority, while the worker is throttled.
//!
//! It uses the same judgement and the same keeps as the worker's laps:
//! [`Broker::retirement_lap`] over closed sessions, then over cleaned
//! sessions' leftover folders. Each plan has the 60 s inspection allowance.
//!
//! Bounds:
//! - One lane process per repository (a lane lock in the host state
//!   directory). The worker takes the same lock for the length of its own
//!   closed and cleaned laps and skips them when it cannot, so the kernel
//!   lock makes the two exclusive; a starting lane waits for the worker's
//!   laps to let go.
//! - One judgement at a time per volume, host-wide (a per-volume turn lock
//!   held for each judgement), so a volume never runs two of the lane's Git
//!   inspections at once.
//! - At most one judgement per run is given longer than its slice (a
//!   checkout an earlier attempt ran out of time on).
//! - Paced by host pressure (a gap between slices while loaded or at
//!   memory warning). It ends at critical memory pressure, once both laps
//!   reach their end (everything judgeable was judged), or after 60
//!   minutes.

use super::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod lock_paths;
mod process_removal;
mod records;
mod status;
mod volume_turn;

pub(crate) use lock_paths::retirement_lane_lock_path;
#[cfg(unix)]
pub(super) use lock_paths::volume_key;
#[cfg(not(unix))]
pub(super) use lock_paths::volume_key;
use records::RETIRE_LANE_LISTING_PROBE_BUDGET;
use records::RETIRE_LANE_LOADED_GAP;
use records::RETIRE_LANE_MAX;
pub(super) use records::RETIRE_LANE_SLICE;
pub(crate) use records::RetirementLaneRecord;
pub(crate) use records::RetirementLaneReport;
pub(super) use records::fresh_waiter;
pub(crate) use records::next_lane_record;
use records::waiter_note_path;
use volume_turn::lock_key;
use volume_turn::take_lane_lock;
pub(super) use volume_turn::take_volume_turn;

/// Meta key: when this repository's worker or lane was last refused the
/// process listing (epoch ms): retirement waits for an unsandboxed runner.
pub(crate) const CHECKOUT_RETIREMENT_LISTING_REFUSED_KEY: &str =
    "checkout_retirement.listing_refused_at_ms";

/// How often a judgement asks again for its volume's turn.
const RETIRE_LANE_TURN_POLL: Duration = Duration::from_millis(250);

/// Meta key: the retirement lane's run record ([`RetirementLaneRecord`]).
pub(crate) const CHECKOUT_RETIREMENT_LANE_RECORD_KEY: &str = "checkout_retirement.lane";

/// Lane runs in a row that retired nothing, with closed checkouts waiting,
/// before `broker status` says so.
pub(crate) const RETIRE_LANE_IDLE_ADVICE_AT: u32 = 3;
