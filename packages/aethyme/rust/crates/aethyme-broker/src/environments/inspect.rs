//! `env status | list | history | logs | supervise` (#1222).
//!
//! Inspection never creates host state: a host where no environment was ever
//! recorded reads as empty, and the supervisor is reported, not started.

mod history;
mod status;
mod store_access;
mod summaries;
mod supervise;

pub(super) use history::{run_history, run_logs};
pub(super) use status::{run_list, run_status};
use store_access::{read_store, root, store_failure, supervisor_status};
use summaries::{required_id, summary, summary_line, supervisor_line};
pub(super) use supervise::run_supervise;
