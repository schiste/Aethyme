//! Running Git and pinning commits.

use super::*;

pub(crate) fn git(repo: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("--no-replace-objects")
        // Loading the index starts a configured fsmonitor, and `check-attr`
        // loads it: a repository's configuration must not run a program
        // during capture. Hooks are pointed nowhere for the same reason.
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .arg("-C")
        .arg(repo)
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        // A partial clone must not fetch what it lacks: a missing object is
        // reported as missing.
        .env("GIT_NO_LAZY_FETCH", "1")
        // Grafts rewrite parents and would change the ancestry answer.
        .env("GIT_GRAFT_FILE", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0");
    for name in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ] {
        command.env_remove(name);
    }
    // Configuration injected through the environment by the caller.
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy();
        if name.starts_with("GIT_CONFIG_KEY_") || name.starts_with("GIT_CONFIG_VALUE_") {
            command.env_remove(name.as_ref());
        }
    }
    command
}

pub(super) fn git_output(repo: &Path, args: &[&str]) -> Result<std::process::Output, ArchiveError> {
    git(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| ArchiveError::Git {
            detail: format!("could not run git {args:?}: {error}"),
        })
}

pub(super) fn git_text(repo: &Path, args: &[&str]) -> Result<String, ArchiveError> {
    let output = git_output(repo, args)?;
    if !output.status.success() {
        return Err(ArchiveError::Git {
            detail: format!(
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Resolve `revision` to the exact commit it names now. Capture takes the
/// result, so a branch that moves afterwards does not change what is retained.
pub fn pin_commit(repo: &Path, revision: &str) -> Result<CommitOid, ArchiveError> {
    let output = git_output(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{revision}^{{commit}}"),
        ],
    )?;
    if !output.status.success() {
        return Err(ArchiveError::UnknownRevision {
            revision: revision.to_string(),
        });
    }
    CommitOid::parse(String::from_utf8_lossy(&output.stdout).trim())
}
