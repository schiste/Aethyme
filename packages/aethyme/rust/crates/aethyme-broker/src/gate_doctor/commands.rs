//! What a gate command needs isolated.

use super::*;

pub(super) fn is_repository_wide(gate: &Gate) -> bool {
    gate.triggers.is_empty()
        || gate
            .triggers
            .iter()
            .any(|trigger| matches!(trigger.as_str(), "*" | "**" | "**/*"))
}

pub(super) fn command_needs_isolation(command: &str) -> bool {
    [
        "docker ",
        "docker-compose",
        "postgres",
        "pg_isready",
        "psql ",
    ]
    .iter()
    .any(|token| command.contains(token))
}

pub(super) fn service_family(command: &str) -> &'static str {
    if command.contains("docker ") || command.contains("docker-compose") {
        "docker"
    } else {
        "postgresql"
    }
}
