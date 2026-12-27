//! The configuration of a push to one destination.

use super::*;

pub(in super::super) fn push_query_config(
    entries: &[GitConfigEntry],
    remote: &str,
    exact_url: &str,
) -> Result<Vec<GitConfigEntry>, GitError> {
    if exact_url.len() > MAX_PUSH_QUERY_CONFIG_BYTES {
        return Err(GitError::Git {
            args: "ls-remote --refs <endpoint>".into(),
            stderr: "push endpoint exceeded its bounded replay limit".into(),
        });
    }
    let mut replay = Vec::with_capacity(entries.len() + 1);
    for entry in entries {
        if is_rewrite_or_include_key(&entry.key) || is_repository_context_key(&entry.key) {
            continue;
        }
        if is_remote_config_key(&entry.key) {
            if let Some(option) = selected_remote_option(&entry.key, remote) {
                if option.eq_ignore_ascii_case("url") || option.eq_ignore_ascii_case("pushurl") {
                    continue;
                }
                replay.push(GitConfigEntry {
                    key: format!("remote.{PUSH_EVIDENCE_REMOTE}.{option}"),
                    value: entry.value.clone(),
                });
            }
            continue;
        }
        replay.push(entry.clone());
    }
    replay.push(GitConfigEntry {
        key: format!("remote.{PUSH_EVIDENCE_REMOTE}.url"),
        value: exact_url.into(),
    });
    let replay_bytes = replay.iter().try_fold(0usize, |total, entry| {
        total
            .checked_add(entry.key.len())
            .and_then(|total| total.checked_add(entry.value.len()))
    });
    if replay.len() > MAX_PUSH_QUERY_CONFIG_ENTRIES
        || replay_bytes.is_none_or(|bytes| bytes > MAX_PUSH_QUERY_CONFIG_BYTES)
    {
        return Err(GitError::Git {
            args: "ls-remote --refs <endpoint>".into(),
            stderr: "effective Git configuration exceeded its bounded replay limit".into(),
        });
    }
    Ok(replay)
}

/// Remove inherited repository/config routing and then use an isolated bare
/// Gitdir. Other effective config is explicitly replayed by the caller, so
/// credential helpers and transport settings retain their source-checkout
/// values while URL rewrite rules cannot be applied a second time.
pub(in super::super) fn clear_git_repository_context(command: &mut Command, empty_global: &Path) {
    for variable in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_CEILING_DIRECTORIES",
        "GIT_DISCOVERY_ACROSS_FILESYSTEM",
        "GIT_PREFIX",
        "GIT_CONFIG",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ] {
        command.env_remove(variable);
    }
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", empty_global);
}
