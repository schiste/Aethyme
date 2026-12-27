//! Coordinated operation rows and history pages.

use super::*;

/// Durable intent recorded before a coordinated command starts.
#[derive(Debug, Clone)]
pub struct NewCoordinatedOperation {
    pub session_id: i64,
    pub provider: OperationProvider,
    pub repository: String,
    pub scope: String,
    pub effect: OperationEffect,
    pub authorization_reason: Option<String>,
    /// Redacted JSON array. Secret-bearing argument values never enter the DB.
    pub command_json: String,
    pub pid: i64,
    pub host_operation_id: Option<String>,
    pub identity_provenance: OperationIdentityProvenance,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CoordinatedOperation {
    pub id: i64,
    pub session_id: i64,
    pub provider: OperationProvider,
    pub repository: String,
    pub scope: String,
    pub effect: OperationEffect,
    pub status: OperationStatus,
    pub authorization_reason: Option<String>,
    pub command_json: String,
    pub pid: i64,
    pub exit_code: Option<i64>,
    pub details_json: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub finished_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_operation_id: Option<String>,
    pub identity_provenance: OperationIdentityProvenance,
    /// Local caller/holder details for this operation; absent on legacy rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_provenance: Option<serde_json::Value>,
}

pub const DEFAULT_OPERATION_HISTORY_LIMIT: u32 = 50;

pub const MAX_OPERATION_HISTORY_LIMIT: u32 = 500;

/// Stable newest-first query contract for the coordinated-operation journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationHistoryQuery {
    pub limit: u32,
    /// Exclusive operation-id cursor. Only rows with smaller ids are returned.
    pub before_id: Option<i64>,
    pub session_id: Option<i64>,
    pub status: Option<OperationStatus>,
    pub repository: Option<String>,
    pub provider: Option<OperationProvider>,
}

impl Default for OperationHistoryQuery {
    fn default() -> Self {
        Self {
            limit: DEFAULT_OPERATION_HISTORY_LIMIT,
            before_id: None,
            session_id: None,
            status: None,
            repository: None,
            provider: None,
        }
    }
}

/// One stable cursor page from the coordinated-operation journal.
#[derive(Debug, Clone, serde::Serialize)]
pub struct OperationHistoryPage {
    pub operations: Vec<CoordinatedOperation>,
    pub next_before_id: Option<i64>,
}
