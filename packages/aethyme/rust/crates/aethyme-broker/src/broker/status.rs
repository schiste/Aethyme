use super::*;

mod advice;
mod brief;
mod brief_build;
mod build_full;
mod capacity_advice;
mod current;
mod doctor;
mod doctor_checks;
mod full;
mod gc_advice;
mod handoff;
mod pr_watch_advice;
mod probe_advice;
mod remote_default;
mod representation;
mod session_context;
mod snapshots;
mod stale_advice;
mod unpushed;
mod version_repair;

use handoff::pending_operation_views;

/// `deferred_checks` name for the linked-checkout capacity check.
const CHECKOUT_CAPACITY_CHECK: &str = "checkout_capacity";
