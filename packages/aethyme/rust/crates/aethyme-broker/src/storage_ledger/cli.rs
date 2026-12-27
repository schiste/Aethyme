//! `aethyme storage`: read the ledger; run or start the worker.

use super::check::{self, Summary, human};
use super::{Budgets, Class, Ledger, policy, root_kind_name};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

mod archive_advice;
mod archive_listing;
mod archive_marks;
mod backlog_advice;
mod dispatch;
mod status_advice;
mod status_json;
mod status_text;

pub(crate) use archive_advice::recovery_archive_bound_advice;
pub(super) use archive_advice::unlanded_archive_evidence;
use archive_advice::{UNLANDED_ARCHIVE_EXAMPLES, budget_config_invalid_advice};
use archive_listing::archives;
pub use archive_listing::archives_value;
pub use archive_marks::{archive_path, dismiss_archive, keep_archive};
pub(super) use backlog_advice::{
    command_temp_backlog_advice, session_scratch_advice, staged_deletion_advice,
};
pub use dispatch::run;
pub use status_advice::status_advice;
pub use status_json::{artifact_max_age_status, status_value};
use status_text::{status, unlanded_at_age_line};
