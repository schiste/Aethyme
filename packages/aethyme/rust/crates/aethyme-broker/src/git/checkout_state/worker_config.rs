//! Settings read before a checkout is written.

use super::*;

pub(in super::super) fn checkout_worker_default_from_config(
    config: Result<String, GitError>,
    available_cpus: usize,
) -> Option<&'static str> {
    match config {
        Err(GitError::Git { stderr, .. }) if stderr.is_empty() && available_cpus >= 8 => {
            Some("checkout.workers=8")
        }
        Err(GitError::Git { stderr, .. }) if stderr.is_empty() && available_cpus >= 4 => {
            Some("checkout.workers=4")
        }
        // A configured value, including an invalid one, belongs to Git.
        // An unreadable config must not be mistaken for an absent value.
        _ => None,
    }
}

pub(in super::super) fn git_config_bool_or_unset(
    cwd: &Path,
    key: &str,
) -> Result<Option<bool>, GitError> {
    match run_git(cwd, &["config", "--bool", "--get", key]) {
        Ok(value) if value == "true" => Ok(Some(true)),
        Ok(value) if value == "false" => Ok(Some(false)),
        Ok(value) => Err(GitError::UntrustedOutput {
            detail: format!("git config returned invalid boolean for {key}: {value:?}"),
        }),
        Err(GitError::Git { stderr, .. }) if stderr.is_empty() => Ok(None),
        Err(error) => Err(error),
    }
}

impl GitRepo {
    // Respect an operator's effective Git setting. Only supply a bounded
    // command-local default when configuration is absent and the host has
    // enough CPUs; never write repository or global configuration.
    pub(in super::super) fn checkout_worker_default(
        &self,
        available_cpus: usize,
    ) -> Option<&'static str> {
        if available_cpus < 4 {
            return None;
        }
        checkout_worker_default_from_config(
            run_git(&self.root, &["config", "--get", "checkout.workers"]),
            available_cpus,
        )
    }
}
