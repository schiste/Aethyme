//! Reading the recorded interrupted trees.

use super::*;

/// Re-prove a remembered path before continuing removal. A known mismatch
/// revokes only this path's old removal authority; an I/O failure is different
/// because it says nothing about whether that authority is still valid.
pub(in super::super) fn interrupted_tree_state(
    root: &Path,
    path: &Path,
    extras: &[String],
) -> InterruptedTreeState {
    let Ok(relative) = path.strip_prefix(root) else {
        return InterruptedTreeState::Revoked("outside_worktree");
    };
    let components = relative.components().collect::<Vec<_>>();
    if components.is_empty()
        || !components
            .iter()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return InterruptedTreeState::Revoked("unsafe_path_components");
    }
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return InterruptedTreeState::Revoked("invalid_artifact_name");
    };
    if crate::artifact_catalog::unattended_witness(name, extras).is_none() {
        return InterruptedTreeState::Revoked("not_unattended_artifact");
    }
    let inspect_directory = |candidate: &Path| match std::fs::symlink_metadata(candidate) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            InterruptedTreeState::Blocked("symlink_component")
        }
        Ok(metadata) if metadata.is_dir() => InterruptedTreeState::Resume,
        Ok(_) => InterruptedTreeState::Blocked("not_directory"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            InterruptedTreeState::Revoked("path_missing")
        }
        Err(_) => InterruptedTreeState::Unavailable("metadata_unavailable"),
    };
    let root_state = inspect_directory(root);
    if root_state != InterruptedTreeState::Resume {
        return root_state;
    }
    let mut walked = root.to_path_buf();
    for component in &components {
        walked.push(component);
        let state = inspect_directory(&walked);
        if state != InterruptedTreeState::Resume {
            return state;
        }
    }
    match (std::fs::canonicalize(root), std::fs::canonicalize(path)) {
        (Ok(canonical_root), Ok(canonical_path)) => {
            if canonical_path != canonical_root && canonical_path.starts_with(&canonical_root) {
                InterruptedTreeState::Resume
            } else {
                InterruptedTreeState::Blocked("outside_worktree")
            }
        }
        (Err(error), _) | (_, Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            InterruptedTreeState::Revoked("path_missing")
        }
        _ => InterruptedTreeState::Unavailable("canonicalization_unavailable"),
    }
}

/// Read either the legacy single absolute path or the current bounded path
/// queue. Invalid and oversized state is kept fail-closed by the caller.
pub(in super::super) fn decode_interrupted_paths(value: Option<&str>) -> Result<Vec<String>, ()> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(Vec::new());
    };
    if value.len() > ARTIFACT_SWEEP_INTERRUPTED_VALUE_MAX_BYTES {
        return Err(());
    }
    let decoded = if value.starts_with('[') {
        serde_json::from_str::<Vec<String>>(value).map_err(|_| ())?
    } else {
        vec![value.to_string()]
    };
    if decoded.len() > ARTIFACT_SWEEP_INTERRUPTED_PATHS_MAX
        || decoded.iter().any(|path| !Path::new(path).is_absolute())
    {
        return Err(());
    }
    let mut unique = Vec::with_capacity(decoded.len());
    let mut seen = BTreeSet::new();
    for path in decoded {
        if seen.insert(path.clone()) {
            unique.push(path);
        }
    }
    Ok(unique)
}
