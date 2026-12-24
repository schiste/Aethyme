//! Activity, idle parking and pins (#1213).
//!
//! "Has anyone used this environment in the last N minutes?" has several
//! answers, and HTTP traffic alone is the wrong one for agents: a test suite
//! talking to an environment's database sends nothing through a proxy. So
//! activity has several sources, all biased toward keeping an environment
//! awake:
//!
//! - **touch**: the mtime of `<env dir>/activity`. `env touch`, `env exec`,
//!   `env up` and (later) proxy requests update it with a `utimes`, which
//!   takes no database lock and so never contends with admission.
//! - **busy markers**: `env exec` writes `<env dir>/busy/<pid>-<start>` for the
//!   life of its command. An environment with a live marker is never idle,
//!   however old its last touch.
//! - **activity probes**: a component's `activity_probe` command exits 0
//!   when there is activity, and exits 1 without stderr when idle. Error output,
//!   other exit codes, signals,
//!   timeouts and execution failures count as active: failing toward staying up.
//!
//! The supervisor parks an `active`, unpinned environment with no live busy
//! marker whose last activity is older than its `idle_seconds`.
//!
//! **Caps (#1293).** The host file can cap both keep-awake signals:
//! `max_pin_seconds` bounds new `env pin --for` requests, and
//! `max_exec_busy_seconds` bounds a proven-live `env exec` marker. Past that
//! cap the command and marker remain, but the environment can park. Uncertain
//! marker or process state stays busy and is never made safe by the cap.

#[cfg(test)]
use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::Duration;

mod busy_marker;
mod busy_state;
mod clock;
mod idleness;
mod marker_file;
mod park_idle;
mod touch;

#[cfg(test)]
use busy_state::busy_state_for_directory_error;
pub use busy_state::{busy_state, has_live_busy_marker};
use clock::busy_cap_reached;
pub use clock::{now_ms, tighter};
use marker_file::{marker_started_at_ms, open_busy_marker, same_file_identity, same_path_entry};
use touch::env_dir;
pub use touch::{last_touch_ms, touch};

pub const ACTIVITY_FILE: &str = "activity";

pub const BUSY_DIRECTORY: &str = "busy";

const MAX_BUSY_MARKER_BYTES: u64 = 4096;

pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Longest pin `env pin --for` accepts.
pub const MAX_PIN: Duration = Duration::from_secs(24 * 3600);

/// A live command running against an environment.
pub struct BusyMarker {
    path: PathBuf,
}

/// What the busy markers say at `now`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusyState {
    Idle,
    Busy,
    /// Only commands running longer than `max_exec_busy_seconds` (#1293).
    Capped,
}

#[cfg(test)]
mod cap_tests {
    use super::{BusyState, busy_cap_reached, busy_state_for_directory_error};
    use std::io::{Error, ErrorKind};
    use std::time::Duration;

    #[test]
    fn busy_cap_comparison_is_widened_and_requires_known_nonnegative_age() {
        assert_eq!(
            busy_cap_reached(105_000, 100_000, Duration::from_secs(5)),
            Some(true)
        );
        assert_eq!(
            busy_cap_reached(104_999, 100_000, Duration::from_secs(5)),
            Some(false)
        );
        assert_eq!(
            busy_cap_reached(100_000, 100_000, Duration::ZERO),
            Some(true)
        );
        assert_eq!(busy_cap_reached(99_999, 100_000, Duration::ZERO), None);
        assert_eq!(busy_cap_reached(-1, 0, Duration::ZERO), None);
        assert_eq!(
            busy_state_for_directory_error(&Error::from(ErrorKind::NotFound)),
            BusyState::Idle
        );
        assert_eq!(
            busy_state_for_directory_error(&Error::from(ErrorKind::PermissionDenied)),
            BusyState::Busy
        );
        assert_eq!(
            busy_cap_reached(105_000, 100_000, Duration::from_secs(u64::MAX)),
            Some(false)
        );
    }
}

/// Why an environment is (not) idle, for status output and tests.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Idleness {
    Pinned {
        until: i64,
    },
    Busy,
    Probed,
    Recent {
        last_activity_at: i64,
        idle_after: i64,
    },
    Idle {
        last_activity_at: i64,
        idle_for_ms: i64,
        /// A command is still running, past `max_exec_busy_seconds`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        busy_capped: bool,
    },
}
