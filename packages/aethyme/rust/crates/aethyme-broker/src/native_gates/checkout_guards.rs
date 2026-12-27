//! Refusing redirected or misplaced checkouts.

use super::*;

pub(super) fn refuse_git_redirects() -> Result<(), NativeGateError> {
    if std::env::vars_os().any(|(k, value)| {
        let key = k.to_string_lossy();
        key.starts_with("GIT_")
            && !(key == "GIT_PAGER" && matches!(value.to_str(), Some("" | "cat" | "/bin/cat")))
    }) {
        return Err(NativeGateError::Unsupported(
            "inherited Git environment is outside this profile".into(),
        ));
    }
    Ok(())
}

pub(super) fn require_explicit_trust(
    broker: &Broker,
    policy: &crate::broker::gate_trust::GatePolicy,
) -> Result<(), NativeGateError> {
    use crate::broker::gate_trust::{TrustDecision, assess_trusted_for_host_state};
    let main_root = broker.main_root_path();
    let host_state_dir = broker.storage_context().host_state_dir.clone();
    match assess_trusted_for_host_state(&main_root, host_state_dir.as_deref(), policy, None)? {
        TrustDecision::Trusted | TrustDecision::NoCommands => Ok(()),
        TrustDecision::Grandfathered | TrustDecision::TestEscape => {
            Err(NativeGateError::Unsupported(
                "native jobs require an explicit current policy approval".into(),
            ))
        }
    }
}

pub(super) fn checked_checkout_placement(
    root: &Path,
    repository: &Path,
) -> Result<(), NativeGateError> {
    let root = root.canonicalize()?;
    let repository = repository.canonicalize()?;
    if root.starts_with(repository)
        || root.ancestors().any(|ancestor| {
            ancestor.join(".git").exists()
                || ancestor.join("Cargo.toml").exists()
                || ancestor.join("package.json").exists()
                || ancestor.join("pyproject.toml").exists()
                || ancestor.join("go.mod").exists()
        })
    {
        return Err(NativeGateError::Unsupported(
            "native checkout must be outside enclosing repositories and project manifests".into(),
        ));
    }
    Ok(())
}

pub(super) fn bounded_git(repo: &Path, args: &[&str]) -> Result<(), NativeGateError> {
    let mut command = archive::git(repo);
    command.args(args).stdin(std::process::Stdio::null());
    let output =
        crate::bounded_output::output_limited(&mut command, Duration::from_secs(10), 1024 * 1024)?;
    if !matches!(output,crate::bounded_output::LimitedOutput::Completed(ref out) if out.status.success())
    {
        return Err(NativeGateError::Unsupported(
            "exact private Git metadata unavailable".into(),
        ));
    }
    Ok(())
}
