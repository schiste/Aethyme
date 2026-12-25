//! CLI for `aethyme broker ...` — a thin client of [`crate::Broker`].
//!
//! Owned by the broker crate (not the router binary) so the command
//! surface and the library evolve together; the `aethyme` router just
//! dispatches here. Contract: no logic beyond argument parsing and
//! rendering, and every command has a `--json` form whose shape comes
//! from the library's serializable types (#32).

use crate::broker::Broker;
use crate::cli_output::out;
use flags::*;
use gates::*;
use gc_storage::*;
use git_gh::*;
use insights::*;
use integration::*;
use leases::*;
use merge_chain::*;
use render::*;
use report::*;
use resources::*;
use review::*;
use session::*;
use status::*;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use submit::*;
pub use surface::{
    ADVANCED_VERBS, PUBLIC_VERBS, REMOVED_SPELLING_RELEASE, Resolution, help_text, public_forms,
    removed_spelling_message, resolve, wants_help,
};
use telemetry::*;
pub(crate) use telemetry::{
    HookSample, output_measurement_opted_in as hook_metrics_enabled, record_hook_metric,
};
pub use telemetry::{measure_engine_command, run_knowledge};
use watch::*;

mod advance;
mod boundary_check;
mod checkout_refresh;
mod command_advisories;
mod compatibility;
mod dispatch;
mod entry;
mod error_reports;
mod errors;
mod event_watch;
mod flags;
mod gates;
mod gc_storage;
mod git_gh;
pub(crate) mod insights;
mod integration;
mod interrupted;
mod knowledge_maintenance;
mod lease_heartbeat;
mod leases;
mod main_checkout;
mod main_graph;
mod merge_chain;
mod opening;
mod operation_context;
mod parse_arguments;
mod parsed;
mod proof;
mod proof_check;
mod proof_comment;
mod proof_input;
mod proof_project;
mod proof_render;
mod render;
mod report;
mod resolved;
mod resources;
mod review;
mod scorecard;
mod service;
mod session;
mod session_holder;
mod status;
mod status_compact;
mod status_context;
pub(crate) mod status_extras;
mod status_revision;
mod submit;
mod surface;
mod task_lease;
mod telemetry;
#[cfg(test)]
mod tests;
mod usage_error;
mod usage_text;
mod watch;

use checkout_refresh::maybe_fast_forward_main_checkout;
use command_advisories::surface_command_advisories;
#[cfg(test)]
use command_advisories::surfaces_command_advisories;
pub use compatibility::CompatibilityMode;
pub use compatibility::ReadOnlyCompatibility;
use compatibility::gc_service_may_repair;
use compatibility::mark_read_only_snapshot;
use compatibility::read_only_refusal;
use dispatch::command_can_discard_work;
use dispatch::run_inner;
pub use entry::run;
pub use entry::run_resolved;
pub use entry::run_with_mode;
use error_reports::report_command_error;
pub use error_reports::report_dispatch_error;
#[cfg(test)]
use errors::ErrorRendering;
use errors::emit_cli_error;
use errors::error_output_for_command;
pub use errors::json_requested;
use lease_heartbeat::closed_session_command_reaches_handler;
use lease_heartbeat::heartbeat_session_task_lease;
use lease_heartbeat::note_task_lease_read_allowed;
use opening::open_broker;
use opening::open_broker_for_explicit_worktree_root_recovery;
use opening::warn_stale_broker_binary;
use operation_context::HOLDER_GUARDED;
use operation_context::SessionOperationContext;
use operation_context::acquire_session_operation_context;
use parse_arguments::parse;
use parsed::Parsed;
use resolved::run_resolved_with_mode_inner;
use session_holder::admit_caller;
use session_holder::admit_session_holder;
use session_holder::bind_caller_as_holder;
use session_holder::downgrade_unsupported_session_operation;
use status_context::routine_status;
pub use status_context::run_resolved_with_mode;
pub use status_context::with_status_read_context;
use task_lease::TaskLeaseCommandClass;
use task_lease::gc_service_administration;
use task_lease::sessionless_automation_command;
use task_lease::task_lease_command_class;
use usage_error::UsageError;
use usage_text::USAGE;

const RESOURCES_RECONCILE_USAGE: &str =
    "usage: aethyme broker advanced resources reconcile <lease-id> --confirm <generation> [--json]";

const OPERATIONS_RECONCILE_USAGE: &str = "usage: aethyme broker advanced operations reconcile \
     --operation <id|host-operation-id> (--outcome <succeeded|failed> | --inspect-remote) --reason <text> [--json]";

const OPERATIONS_SHOW_USAGE: &str =
    "usage: aethyme broker advanced operations show <id|host-operation-id> [--json]";

const OPERATIONS_STATS_USAGE: &str = "usage: aethyme broker advanced operations stats [--repo <canonical-id>] [--limit <n>] [--json]";

const EXEC_STATUS_USAGE: &str = "usage: aethyme broker advanced exec-status --session <id> [--receipt <32-hex-id> | --limit <1..100>] [--json]";

const ADVISORIES_SHOW_USAGE: &str = "usage: aethyme broker advanced advisories show <id> [--json]";

const ADVISORIES_ACK_USAGE: &str = "usage: aethyme broker advanced advisories ack <id> [--json]";

const ADVISORIES_SUPPRESS_USAGE: &str =
    "usage: aethyme broker advanced advisories suppress <id> [--json]";

const INTEGRATION_RECONCILE_USAGE: &str = "usage: aethyme broker advanced integration reconcile \
     --upstream <ref> [--resolution-file <path>] [--write-resolution-template <path>] \
     [--dry-run | --apply --confirm <sha256>] [--json]";
