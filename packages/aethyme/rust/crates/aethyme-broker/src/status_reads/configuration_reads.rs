//! Reads shared by one status request.

use super::*;

pub(crate) fn git_identity(
    cwd: &Path,
    args: &[&str],
    read: impl FnOnce() -> Result<String, crate::GitError>,
) -> Result<String, crate::GitError> {
    // Only checkout identity is shared. Refs, PIDs, locks, worktree activity,
    // remote targets and arbitrary Git commands are always read normally.
    if !matches!(args, ["rev-parse", "--show-toplevel" | "--git-common-dir"])
        || !CONTEXT.with(|context| context.borrow().is_some())
    {
        return read();
    }
    let key = (
        cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf()),
        args.iter().map(|arg| (*arg).to_string()).collect(),
    );
    if let Some(value) = CONTEXT.with(|context| {
        context
            .borrow()
            .as_ref()
            .and_then(|context| context.identities.get(&key).cloned())
    }) {
        return Ok(value);
    }
    let value = read()?;
    CONTEXT.with(|context| {
        if let Some(context) = context.borrow_mut().as_mut()
            && context.identities.len() < 64
        {
            context.identities.insert(key, value.clone());
        }
    });
    Ok(value)
}

/// The repository configuration as TOML text with its source, or why it could
/// not be resolved (for example both `config.toml` and `config.yaml`).
pub(crate) type ConfigurationRead =
    Result<Option<(String, &'static str)>, aethyme_config::ConfigSourceError>;

pub(crate) type CommittedConfigurationRead =
    Result<Option<String>, aethyme_config::ConfigSourceError>;

/// The committed default-branch config observed during this invocation.
///
/// Absence and failures are cached too: every consumer in one command uses
/// the same observation, while the next invocation resolves the ref again.
pub(crate) fn committed_configuration(
    root: &Path,
    read: impl FnOnce() -> CommittedConfigurationRead,
) -> CommittedConfigurationRead {
    if let Some(value) = CONTEXT.with(|context| {
        context
            .borrow()
            .as_ref()
            .and_then(|context| context.committed_configurations.get(root).cloned())
    }) {
        return value;
    }
    let value = read();
    CONTEXT.with(|context| {
        if let Some(context) = context.borrow_mut().as_mut()
            && context.committed_configurations.len() < 64
        {
            context
                .committed_configurations
                .insert(root.to_path_buf(), value.clone());
        }
    });
    value
}

pub(crate) fn configuration(
    root: &Path,
    read: impl FnOnce() -> ConfigurationRead,
) -> ConfigurationRead {
    if let Some(value) = CONTEXT.with(|context| {
        context
            .borrow()
            .as_ref()
            .and_then(|context| context.configurations.get(root).cloned())
    }) {
        return value;
    }
    let value = read();
    if matches!(value, Ok(None)) {
        return value;
    }
    CONTEXT.with(|context| {
        if let Some(context) = context.borrow_mut().as_mut()
            && context.configurations.len() < 64
        {
            context
                .configurations
                .insert(root.to_path_buf(), value.clone());
        }
    });
    value
}
