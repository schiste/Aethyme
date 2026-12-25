//! Checking the Git and Aethyme binaries in use.

use super::*;

pub(super) fn check_git_version() -> Check {
    let output = std::process::Command::new("git").arg("--version").output();
    let Ok(output) = output else {
        return Check {
            id: "certify.git-version",
            status: CheckStatus::Fail,
            detail: "git not found on PATH".into(),
        };
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let version = text
        .split_whitespace()
        .nth(2)
        .unwrap_or_default()
        .to_string();
    let mut parts = version.split('.').filter_map(|p| p.parse::<u32>().ok());
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    let minimum = crate::release_compatibility::minimum_git_version_parts();
    if (major, minor) >= minimum {
        Check {
            id: "certify.git-version",
            status: CheckStatus::Pass,
            detail: format!(
                "git {version} (≥ {} required for merge simulation)",
                crate::MINIMUM_GIT_VERSION
            ),
        }
    } else {
        Check {
            id: "certify.git-version",
            status: CheckStatus::Fail,
            detail: format!(
                "git {version} — merge simulation needs git ≥ {}",
                crate::MINIMUM_GIT_VERSION
            ),
        }
    }
}

pub(super) fn check_git_output() -> Check {
    // Deliberately not a second probe. The dirtiness predicates refuse to
    // answer when git output is rewritten, and an operator reading `certify`
    // is trying to find out whether that refusal will fire -- two
    // independent implementations of "is this git honest" could answer that
    // question differently, which is the one outcome nobody could debug.
    match crate::git::git_output_trust() {
        crate::git::GitOutputTrust::Undecorated { resolved, bypassed } if bypassed.is_empty() => {
            Check {
                id: "certify.git-output",
                status: CheckStatus::Pass,
                detail: format!(
                    "git preserves known-empty porcelain output (resolved: {})",
                    resolved.display()
                ),
            }
        }
        // The broker routed around the wrapper and, since #177, drops its
        // directory from the PATH it hands gate commands. The machine still
        // has one, and everything the operator runs by hand still meets it --
        // so this stays visible, as a warning rather than a failure, because
        // nothing the broker decides is wrong and failing CI over someone
        // else's PATH would be false.
        crate::git::GitOutputTrust::Undecorated { resolved, bypassed } => Check {
            id: "certify.git-output",
            status: CheckStatus::Warn,
            detail: format!(
                "git output is rewritten earlier on PATH ({}); the broker uses {} instead \
                 and keeps the wrapper out of gate PATH, but your own shell still resolves \
                 it -- remove the wrapper",
                crate::git::join_reasons(bypassed),
                resolved.display()
            ),
        },
        crate::git::GitOutputTrust::Decorated { detail } => Check {
            id: "certify.git-output",
            status: CheckStatus::Fail,
            detail: detail.clone(),
        },
        crate::git::GitOutputTrust::Indeterminate { detail } => Check {
            id: "certify.git-output",
            status: CheckStatus::Skipped,
            detail: detail.clone(),
        },
    }
}

pub(super) fn check_binary_shadowing() -> Check {
    // If `aethyme` on PATH resolves somewhere other than the running
    // binary, a pip entrypoint (or stale build) is shadowing it (#31).
    let current = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    let on_path = which_aethyme().and_then(|p| p.canonicalize().ok());
    match (current, on_path) {
        (Some(current), Some(on_path)) if current == on_path => Check {
            id: "certify.binary-path",
            status: CheckStatus::Pass,
            detail: "the running aethyme is the one on PATH".into(),
        },
        (_, None) => Check {
            id: "certify.binary-path",
            status: CheckStatus::Warn,
            detail: "aethyme is not on PATH — agents will need the full binary path".into(),
        },
        (_, Some(on_path)) => Check {
            id: "certify.binary-path",
            status: CheckStatus::Warn,
            detail: format!(
                "PATH resolves aethyme to {} — a different binary shadows this one (#31)",
                on_path.display()
            ),
        },
    }
}

pub(super) fn check_binary_version(main_root: &Path) -> Check {
    let report = crate::version::inspect_version(main_root);
    let status = match report.status {
        crate::VersionDriftStatus::BehindIntegration
        | crate::VersionDriftStatus::ReleaseBehindIntegration
        | crate::VersionDriftStatus::Unknown => CheckStatus::Warn,
        crate::VersionDriftStatus::Current
        | crate::VersionDriftStatus::AheadOfIntegration
        | crate::VersionDriftStatus::NotAethymeSource => CheckStatus::Pass,
    };
    Check {
        id: "certify.binary-version",
        status,
        detail: report.message,
    }
}
