//! `env up | down | destroy | sweep` (#1211), `park | wake` (#1212),
//! `exec | touch | pin | unpin` (#1213).

mod background;
mod budgets_command;
mod calibrate_command;
mod exec;
mod infer_command;
mod maintenance;
mod phases;
mod pins;
mod prebuild_command;
mod profile_choice;
mod proxy_start;
mod routes_command;
mod session;
mod shared_command;
mod tick;
mod up;

use background::{run_budget_outcomes, run_prebuilds, sync_shared_environments};
pub(super) use budgets_command::run_budgets;
pub(super) use calibrate_command::run_calibrate;
pub(super) use exec::run_exec;
pub(super) use infer_command::run_infer;
pub(super) use maintenance::{run_cache, run_sweep};
pub(super) use phases::{run_destroy, run_down, run_park, run_wake};
pub(super) use pins::{run_pin, run_restart, run_touch, run_unpin};
pub(super) use prebuild_command::run_prebuild;
use profile_choice::existing_at_or_above;
pub(super) use profile_choice::{choose_profile, replace_below_minimum};
use proxy_start::start_proxy;
pub(super) use routes_command::run_routes;
use session::{describe, lifecycle_failure, open, required_id};
use shared_command::attach_shared;
pub(super) use shared_command::run_shared;
pub(super) use up::run_up;

/// Supervisor work for the lifecycle: renew leases, sweep orphans, and stay
/// up while anything needs supervision.
pub struct LifecycleWork {
    pub watch: super::supervisor::StoreWatch,
    /// The proxy starts on the first tick, i.e. only in the supervisor that
    /// won the singleton lock.
    pub proxy_started: bool,
    /// When the last resource sample was taken (#1218).
    pub last_sample: Option<std::time::Instant>,
    /// Shared-environment sync runs off the tick (#1274): a redeploy waits
    /// for health for up to its wake timeout, which must never delay lease
    /// renewal. At most one runs at a time.
    pub shared_sync: Option<std::thread::JoinHandle<()>>,
    /// When budget outcomes were last evaluated (#1239), and the thread doing
    /// it: issue writes reach GitHub, so they never run on the tick.
    pub last_budget_outcomes: Option<std::time::Instant>,
    pub budget_outcomes: Option<std::thread::JoinHandle<()>>,
    /// When prebuilds were last looked at (#1237), and the thread building:
    /// a template can take most of an hour.
    pub last_prebuild: Option<std::time::Instant>,
    pub prebuild: Option<std::thread::JoinHandle<()>>,
}

/// How often a busy proxy port is tried again before giving up: a
/// predecessor that is still exiting frees it within a tick or two, and a
/// port another program owns never frees.
const PROXY_BIND_ATTEMPTS: u32 = 8;
