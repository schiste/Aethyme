//! Coordination and stored scopes.

use super::*;

/// The key two operations must share before they serialise against each other.
///
/// Repository-wide operations keep the bare canonical repository, so #166's
/// "one repository, one lock" still holds for everything that can touch a ref.
/// A resource-scoped operation gets a sub-key derived from that same
/// canonical string, so no spelling difference can fragment it either.
///
/// `::` is deliberate: `validate_remote_key` rejects `#`, `@`, `?` and `://`
/// as credential or URL syntax, and `owner/repo` cannot contain a colon.
pub(super) fn coordination_lock_key(repository: &str, resource: Option<&str>) -> String {
    match resource {
        Some(resource) => format!("{repository}::{resource}"),
        None => repository.to_string(),
    }
}

/// Recompute a recorded operation's resource scope from its stored command.
///
/// `redacted_command` preserves the exact allowlisted thread query and ID, so
/// every operand this reads survives redaction. Recomputing beats trusting the
/// stored `scope` column:
/// that column accepts a caller-declared string, and a caller must never be
/// able to name its way out of the repository lock.
pub(super) fn stored_resource_scope(operation: &CoordinatedOperation) -> Option<String> {
    // A strict spelling whose repository profile was not proven ran on the
    // repository-wide lane and was journaled `repository`; it stays wide.
    if operation.provider == OperationProvider::Git && operation.scope == "repository" {
        return None;
    }
    session_commit_scope(operation).or_else(|| {
        let command: Vec<String> = serde_json::from_str(&operation.command_json).ok()?;
        resource_lock_scope(operation.provider, command.get(1..)?)
    })
}

/// The branch lane of a journaled session-branch commit. The recorded scope is
/// trusted only with its reserved prefix, which no caller can declare.
pub(super) fn session_commit_scope(operation: &CoordinatedOperation) -> Option<String> {
    if operation.provider != OperationProvider::Git {
        return None;
    }
    let command: Vec<String> = serde_json::from_str(&operation.command_json).ok()?;
    git_scopes::recorded_session_commit_scope(command.get(1..)?, &operation.scope)
}
