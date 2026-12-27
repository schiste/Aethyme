//! Probing the repository for a narrow lane.

use super::*;

pub(super) fn probe(
    cwd: &Path,
    args: &[&str],
    deadline: AdmissionDeadline,
    repository: &str,
) -> Result<CapturedOutput, BrokerOpError> {
    let mut command = provider_command(OperationProvider::Git);
    remove_inherited_git_config_overrides(&mut command);
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0");
    let output = output_within_capture_limit(
        command,
        deadline,
        repository,
        "checking the exact Git resource footprint",
        None,
        64 * 1024,
    )?;
    if output.stdout_truncated || output.stderr_truncated {
        return Err(unavailable("resource evidence was truncated"));
    }
    Ok(output)
}

pub(super) fn common_directory(cwd: &Path) -> Result<PathBuf, BrokerOpError> {
    let common = crate::GitRepo::discover(cwd)?.git_common_dir()?;
    std::fs::canonicalize(&common).map_err(|source| BrokerOpError::OperationIo {
        path: common,
        source,
    })
}

pub(in super::super) fn common_lock_key(cwd: &Path) -> Result<String, BrokerOpError> {
    use std::os::unix::fs::MetadataExt;
    let common = common_directory(cwd)?;
    let metadata = std::fs::metadata(&common).map_err(|source| BrokerOpError::OperationIo {
        path: common,
        source,
    })?;
    if !metadata.is_dir() || metadata.ino() == 0 {
        return Err(unavailable("common Git directory identity unavailable"));
    }
    Ok(format!("git-common:{}:{}", metadata.dev(), metadata.ino()))
}

pub(in super::super) fn observe_ref(
    cwd: &Path,
    reference: &str,
    deadline: AdmissionDeadline,
    repository: &str,
) -> Result<Option<String>, BrokerOpError> {
    let output = probe(
        cwd,
        &[
            "for-each-ref",
            "--count=2",
            "--format=%(refname) %(objectname)",
            "--",
            reference,
        ],
        deadline,
        repository,
    )?;
    if !output.status.success() {
        return Err(unavailable("exact local ref inventory failed"));
    }
    let text =
        std::str::from_utf8(&output.stdout).map_err(|_| unavailable("non-UTF-8 ref inventory"))?;
    let mut found = None;
    for line in text.lines() {
        let Some((name, oid)) = line.split_once(' ') else {
            return Err(unavailable("malformed ref inventory"));
        };
        if oid.len() != 40 || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(unavailable("unrecognized object format"));
        }
        if name == reference {
            if found.is_some() {
                return Err(unavailable("duplicate exact ref evidence"));
            }
            found = Some(oid.to_owned());
        }
    }
    Ok(found)
}
