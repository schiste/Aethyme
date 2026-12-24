//! The repository state an artifact was built from.

use super::*;

mod digest;
mod git;
mod name;
mod path_bytes;

pub(in crate::onboarding) use digest::collect_recursive;
pub(in crate::onboarding) use digest::hash_source_entry;
pub(in crate::onboarding) use digest::is_generated_deploy_path;
pub(in crate::onboarding) use git::repository_name;
pub(in crate::onboarding) use git::run_git;
pub(in crate::onboarding) use git::run_git_bytes;
pub(in crate::onboarding) use name::canonical_remote_repository_name;
pub(in crate::onboarding) use name::path_file_name;
#[cfg(test)]
pub(in crate::onboarding) use name::repository_name_from_remote_url;
pub(in crate::onboarding) use path_bytes::path_buf_from_bytes;
pub(in crate::onboarding) use path_bytes::path_bytes;

// ── snapshots ───────────────────────────────────────────────────────────────

pub(in crate::onboarding) struct OnboardingSnapshot {
    pub(in crate::onboarding) repo_name: String,
    pub(in crate::onboarding) source_digest: String,
    pub(in crate::onboarding) source_file_count: usize,
}

pub(in crate::onboarding) fn snapshot_metadata(
    repo_path: &Path,
) -> Result<OnboardingSnapshot, String> {
    let (source_digest, source_file_count) = if repo_path.join(".git").exists() {
        git_snapshot(repo_path)?
    } else {
        filesystem_snapshot(repo_path)?
    };
    Ok(OnboardingSnapshot {
        repo_name: repository_name(repo_path),
        source_digest,
        source_file_count,
    })
}

fn git_snapshot(repo_path: &Path) -> Result<(String, usize), String> {
    let tracked = run_git_bytes(repo_path, &["ls-files", "--cached", "-z"])
        .ok_or_else(|| "git ls-files failed while building onboarding source digest".to_string())?;
    let mut digest = Sha256::new();
    let mut file_count = 0usize;
    for relative in tracked
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
    {
        if is_generated_deploy_path(relative) {
            continue;
        }
        hash_source_entry(&mut digest, repo_path, relative)?;
        file_count += 1;
    }
    Ok((format!("{:x}", digest.finalize()), file_count))
}

fn filesystem_snapshot(repo_path: &Path) -> Result<(String, usize), String> {
    // Python: sorted(repo_path.rglob("*")) — Path ordering compares
    // per-component, not the joined string.
    let mut paths: Vec<PathBuf> = Vec::new();
    collect_recursive(repo_path, &mut paths)?;
    paths.sort_by(|a, b| {
        let parts = |p: &PathBuf| -> Vec<String> {
            p.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect()
        };
        parts(a).cmp(&parts(b))
    });
    let mut digest = Sha256::new();
    let mut file_count = 0usize;
    for path in paths {
        let relative = path
            .strip_prefix(repo_path)
            .map_err(|e| e.to_string())?
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        if is_generated_deploy_path(relative.as_bytes()) {
            continue;
        }
        let metadata =
            std::fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if metadata.is_dir() {
            continue;
        }
        hash_source_entry(&mut digest, repo_path, relative.as_bytes())?;
        file_count += 1;
    }
    Ok((format!("{:x}", digest.finalize()), file_count))
}
