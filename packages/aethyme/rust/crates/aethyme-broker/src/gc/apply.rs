//! Carrying out a reviewed plan, resuming one, and reporting GC health.

use super::*;

mod bounded;
mod confirmed;
mod entry_points;
mod file_delete;
mod health;
mod metrics_trim_removal;
mod resume;
mod with_scope_removal;

use file_delete::{GcFileStep, delete_reviewed_file};
use metrics_trim_removal::trim_reviewed_metrics_log;
