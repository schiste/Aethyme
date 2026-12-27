//! `broker readiness`, `status`, `events`, `metrics`, `doctor`, `init`, `certify` and `scaffold`: reporting on the repository and the broker.

use super::*;

mod doctor_command;
mod doctor_plan;
mod doctor_sections;
mod metrics_command;
mod readiness;
mod repository_commands;
mod status_command;
mod status_form;

pub(super) use doctor_command::run_doctor;
use doctor_plan::run_doctor_apply;
use doctor_plan::run_doctor_plan;
use doctor_sections::render_recent_command_failures;
use doctor_sections::render_unpushed_work;
use doctor_sections::render_waiters;
pub(super) use metrics_command::run_metrics;
pub(super) use readiness::render_status_advice;
pub(super) use readiness::run_readiness;
pub(super) use readiness::upstream_relation;
pub(super) use repository_commands::run_certify_scaffold;
pub(super) use repository_commands::run_events;
pub(super) use repository_commands::run_init;
pub(super) use status_command::run_status;
use status_form::StatusForm;
use status_form::record_status_metric;
use status_form::status_flag_error;
