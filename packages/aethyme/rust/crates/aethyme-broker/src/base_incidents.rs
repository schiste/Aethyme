//! Bounded, advisory ownership of a failure observed on an exact fetched base.
//!
//! Local gate rows and operator-supplied test identifiers are evidence records,
//! not attestations or cache authority. Nothing here relaxes verification.

use crate::{Broker, BrokerOpError};

mod current_base;
mod identifiers;
mod notices;
mod registry;
mod settling;

use current_base::current_base;
pub(crate) use identifiers::invalid;
pub(crate) use identifiers::normalize_test_ids;
pub(crate) use settling::settle_after_gate_runs;

pub const MAX_OPEN_BASE_FAILURE_INCIDENTS: usize = 128;

pub const RETAIN_RESOLVED_BASE_FAILURE_INCIDENTS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BaseFailureIncident {
    pub id: i64,
    pub base_commit: String,
    pub tree_hash: String,
    pub gate_name: String,
    pub definition_hash: String,
    pub execution_profile_hash: String,
    pub owner_session_id: i64,
    pub repair_pr: Option<i64>,
    /// Operator-supplied identifiers; never inferred from partial logs.
    pub test_ids: Vec<String>,
    pub confirmed_run_id: i64,
    pub confirmed_run_created_at: i64,
    pub confirmed_at: i64,
    pub resolved_run_id: Option<i64>,
    pub resolved_base_commit: Option<String>,
    pub resolved_at: Option<i64>,
}
