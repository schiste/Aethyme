//! Fixed resources, shared caches and main-tied commands.

use super::*;

/// Read a decimal port from the front of `text`.
///
/// The whole digit run is consumed, so `:15432` is read as port 15432 and never
/// as 5432 with a stray prefix — it is a hardcoded port either way, and a
/// non-default one is exactly what collides across worktrees.
pub(super) fn port_digits(text: &str) -> Option<(u16, usize)> {
    let end = text
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(text.len());
    if end == 0 {
        return None;
    }
    let value: u16 = text[..end].parse().ok()?;
    Some((value, end))
}

/// Takes the command as written: the variable names it reads are uppercase by
/// convention, so lowercasing first would hide every one of them.
pub(super) fn fixed_resource_identifier(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    // A command that consumes a broker value has already resolved the shared
    // identifier through a lease, so a remaining literal is the image or the
    // far end rather than something this host binds. Matched without case
    // because the documented spelling is uppercase (`AETHYME_RESOURCE_PGPORT`).
    if BROKER_VALUE_PREFIXES
        .iter()
        .any(|prefix| lower.contains(prefix))
    {
        return false;
    }
    hardcoded_port(command).is_some()
        || fixed_shared_name(command)
        || [
            "database_name=",
            "postgres_db=",
            "compose_project_name=",
            "--project-name ",
        ]
        .iter()
        .any(|token| lower.contains(token))
}

pub(super) fn shared_writable_cache(command: &str) -> bool {
    [
        "cargo_target_dir=",
        "pip_cache_dir=",
        "npm_config_cache=",
        "gradle_user_home=",
        "--cache-dir ",
        "maven.repo.local=",
    ]
    .iter()
    .any(|token| command.contains(token))
}

pub(super) fn tied_to_main(command: &str) -> bool {
    [
        "checkout main",
        "switch main",
        "origin/main",
        "refs/heads/main",
        "branch -f main",
        "pull origin main",
    ]
    .iter()
    .any(|token| command.contains(token))
}
