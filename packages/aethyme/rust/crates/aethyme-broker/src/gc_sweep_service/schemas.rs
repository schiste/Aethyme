//! Schema names, paths and probe bounds of the service.

use super::*;

pub(super) const PLAN_SCHEMA: &str = "aethyme.gc-sweep-service-plan/v1";

pub(super) const CONTROL_SCHEMA: &str = "aethyme.gc-sweep-service-control/v1";

pub(super) const RECEIPT_SCHEMA: &str = "aethyme.gc-sweep-service-last-pass/v1";

pub(super) const REFRESH_SCHEMA: &str = "aethyme.gc-sweep-service-refresh/v1";

pub(super) const ERROR_SCHEMA: &str = "aethyme.gc-sweep-service-last-error/v1";

pub(super) const STARTED_SCHEMA: &str = "aethyme.gc-sweep-service-tick-started/v1";

/// Written by a managed tick before it touches the repository or its pools.
pub(super) const TICK_STARTED_RECEIPT: &str = "tick-started.json";

/// A tick that started this long ago and wrote neither a pass nor an error
/// is reported as blocked: one full service interval, after which launchd
/// has already coalesced (skipped) the next tick behind it.
pub(super) const TICK_BLOCKED_AFTER_MS: u64 = SERVICE_INTERVAL_SECONDS * 1000;

/// The command that rebinds this repository's service to the running runtime.
pub(crate) const REFRESH_COMMAND: &str = "aethyme broker gc service refresh";

pub(super) const SERVICE_DIRECTORY: &str = "Library/Application Support/Aethyme/gc-sweep-services";

pub(super) const UNIT_DIRECTORY: &str = "Library/LaunchAgents";

pub(super) const SERVICE_ENV_UUID: &str = "AETHYME_GC_SWEEP_SERVICE_UUID";

pub(super) const SERVICE_ENV_GENERATION: &str = "AETHYME_GC_SWEEP_SERVICE_GENERATION";

/// The search path the sweep runs with. launchd starts a job with only
/// `/usr/bin:/bin:/usr/sbin:/sbin`, where the system Git resolves but a
/// Homebrew `jj` does not: every jj lane (removal forget, orphan workspace
/// forget, operation-history trim) then failed to spawn with ENOENT, so
/// only sweeps started from an agent's shell ever ran them. The same list
/// the PR-watch service uses.
pub(super) const SERVICE_PATH: &str =
    "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";

pub(super) const SERVICE_INTERVAL_SECONDS: u64 = 900;

pub(super) const MAX_RECEIPT_BYTES: usize = 4096;

pub(super) const VERSION_PROBE_BYTES: usize = 4096;

pub(super) const VERSION_PROBE_BUDGET: Duration = Duration::from_secs(2);
