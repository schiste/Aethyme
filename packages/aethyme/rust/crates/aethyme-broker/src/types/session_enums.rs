//! Stored strings for sessions, their cleanup state and scopes.

use super::*;

text_enum!(SessionOrigin, "sessions.origin", {
    Adopted => "adopted",
    Spawned => "spawned",
});

text_enum!(SessionStatus, "sessions.status", {
    Active => "active",
    Idle => "idle",
    Stale => "stale",
    Exited => "exited",
    Closed => "closed",
    Cleaned => "cleaned",
});

impl SessionStatus {
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Closed | Self::Cleaned)
    }
}

text_enum!(SessionCleanupState, "sessions.cleanup_state", {
    Open => "open",
    Closed => "closed",
    Cleaned => "cleaned",
});

text_enum!(ScopeKind, "session_scopes.kind", {
    Symbol => "symbol",
});

// Unknown: derived from task text, where the intent cannot be inferred.
// Extend:  adds behaviour without changing what existing callers see.
// Replace: rewrites the target, so existing callers must be migrated.
// Remove:  takes the target away.
text_enum!(ScopeOperation, "session_scopes.operation", {
    Unknown => "unknown",
    Extend => "extend",
    Replace => "replace",
    Remove => "remove",
});

// Declared: stated by the operator or agent.
// Derived:  inferred from the session task against the graph.
text_enum!(ScopeSource, "session_scopes.source", {
    Declared => "declared",
    Derived => "derived",
});

text_enum!(LeaseKind, "leases.kind", {
    Implicit => "implicit",
    Explicit => "explicit",
});
