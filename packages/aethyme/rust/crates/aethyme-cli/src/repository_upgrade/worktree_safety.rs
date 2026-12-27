//! Refusing to write over unreviewed state.

use super::*;

pub(super) fn managed_path_blocker(repo: &Path, relative: &str) -> Result<Option<String>, String> {
    let components = Path::new(relative).components().collect::<Vec<_>>();
    let mut current = repo.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        current.push(component.as_os_str());
        let metadata = match std::fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("inspect {relative}: {error}")),
        };
        if metadata.file_type().is_symlink() {
            return Ok(Some(format!(
                "managed path {relative} crosses symlink {}; repository upgrades never write through symlinks",
                current.strip_prefix(repo).unwrap_or(&current).display()
            )));
        }
        let final_component = index + 1 == components.len();
        if final_component && !metadata.is_file() {
            return Ok(Some(format!(
                "managed path {relative} exists but is not a regular file"
            )));
        }
        if !final_component && !metadata.is_dir() {
            return Ok(Some(format!(
                "managed path {relative} crosses non-directory {}",
                current.strip_prefix(repo).unwrap_or(&current).display()
            )));
        }
    }
    Ok(None)
}

pub(super) fn ensure_apply_worktree_safe(
    repo: &Path,
    plan: &RepositoryUpgradePlan,
    excluded_session_id: Option<i64>,
) -> Result<(), String> {
    let current_head = git(repo, &["rev-parse", "HEAD"])?;
    if current_head != plan.repository_head {
        return Err(format!(
            "repository HEAD moved after review; planned {}, found {current_head}; regenerate the plan",
            plan.repository_head
        ));
    }
    let current_dirty_paths = dirty_paths(repo)?;
    if current_dirty_paths != plan.dirty_paths {
        return Err(
            "repository dirty paths changed after review; regenerate the upgrade plan before applying exact reviewed outputs"
                .into(),
        );
    }
    if !plan.overlapping_dirty_paths.is_empty() {
        return Err(format!(
            "uncommitted changes overlap proposed repository writes: {}; commit them through the managed Aethyme pre-commit lane before upgrading",
            plan.overlapping_dirty_paths.join(", ")
        ));
    }
    let current_sessions = active_session_preconditions(repo, excluded_session_id)?;
    if current_sessions != plan.active_sessions {
        return Err(
            "live broker sessions changed after review; regenerate the upgrade plan before applying"
                .into(),
        );
    }
    if plan.shared_policy_or_gate_migration && !current_sessions.is_empty() {
        return Err(
            "shared policy or gate migration is blocked while broker sessions are active; finish each listed session before upgrading"
                .into(),
        );
    }
    let current_leases = relevant_leases(repo, &plan.planned_paths, excluded_session_id)?;
    if current_leases != plan.relevant_leases {
        return Err(
            "relevant broker leases changed after review; regenerate the upgrade plan before applying"
                .into(),
        );
    }
    for relative in &plan.planned_paths {
        if let Some(blocker) = managed_path_blocker(repo, relative)? {
            return Err(blocker);
        }
    }
    Ok(())
}

pub(super) fn repository_state_digest(repo: &Path, mode: RepositoryMode) -> Result<String, String> {
    aethyme_broker::repository_state_digest(
        repo,
        match mode {
            RepositoryMode::Canonical => aethyme_broker::RepositoryDeploymentMode::Canonical,
            RepositoryMode::LocalOnly => aethyme_broker::RepositoryDeploymentMode::LocalOnly,
        },
    )
}
