//! Session and scope rows.

use super::*;

#[derive(Debug, Clone, serde::Serialize)]
pub struct Session {
    pub id: i64,
    pub worktree_path: String,
    pub branch: String,
    pub origin: SessionOrigin,
    pub status: SessionStatus,
    pub cleanup_state: SessionCleanupState,
    pub closed_at: Option<i64>,
    pub cleanup_completed_at: Option<i64>,
    pub task: Option<String>,
    pub diff_base: Option<String>,
    pub adoption_base: Option<String>,
    /// Immutable checkout HEAD observed when this session was first adopted.
    pub adopted_head: Option<String>,
    /// Session HEAD most recently accepted into integration.
    pub accepted_session_head: Option<String>,
    /// Integration commit produced by that acceptance.
    pub accepted_integration_commit: Option<String>,
    /// Integration tree verified for that acceptance.
    pub accepted_integration_tree: Option<String>,
    /// Queue entry proving the acceptance.
    pub accepted_queue_entry_id: Option<i64>,
    /// Unix epoch milliseconds when the acceptance was recorded.
    pub accepted_at: Option<i64>,
    pub repository_contract: Option<crate::RepositoryContract>,
    pub pid: Option<i64>,
    pub command: Option<String>,
    pub log_path: Option<String>,
    pub exit_code: Option<i64>,
    /// See [`NewSession::agent_identity`].
    pub agent_identity: Option<String>,
    /// Human-facing repository name supplied by the broker or its host.
    pub repository_name: Option<String>,
    /// Chau7 tab name supplied at registration, retained as the stable hook
    /// attribution alias after the visible tab title is broker-managed.
    pub tab_name: Option<String>,
    /// AI provider reported by the host integration, when known.
    pub ai_provider: Option<String>,
    /// Agent-supplied concise name used for the Chau7 tab title.
    pub short_name: Option<String>,
    /// Unix epoch milliseconds.
    pub created_at: i64,
    pub updated_at: i64,
    pub last_activity_at: i64,
}

impl Session {
    pub fn context(&self) -> SessionContext {
        SessionContext {
            repository_name: self.repository_name.clone(),
            tab_name: self.tab_name.clone(),
            ai_provider: self.ai_provider.clone(),
            short_name: self.short_name.clone(),
        }
    }

    /// Compact identity for human-facing blocker/status output.
    pub fn context_label(&self) -> Option<String> {
        let parts = [
            self.repository_name.as_deref(),
            self.tab_name.as_deref(),
            self.ai_provider.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        (!parts.is_empty()).then(|| parts.join(" / "))
    }
}

/// A target a session says it will work on, recorded before the edits exist.
///
/// Leases answer "which paths has this session already touched", recomputed
/// from the diff, so they only describe work that has happened. A scope is the
/// forward-looking counterpart: two sessions can rewrite the same interface
/// from different files and collide with no overlapping path until both land.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionScope {
    pub id: i64,
    pub session_id: i64,
    pub kind: ScopeKind,
    /// The target itself, e.g. a symbol name.
    pub value: String,
    pub operation: ScopeOperation,
    pub source: ScopeSource,
    pub created_at: i64,
    pub released_at: Option<i64>,
}
