//! Removing the candidates of a plan.

use super::*;

pub(super) fn apply_candidate(
    candidate: &StorageCandidate,
    storage_layout: &StorageRootLayout,
) -> Result<u64, String> {
    let storage_root = normalise(storage_layout.path());
    let candidate_root = normalise(&candidate.root_path);
    let current_marker_root = match candidate.kind {
        StorageCandidateKind::OrphanRoot | StorageCandidateKind::EmptyRoot => {
            candidate.path.as_path()
        }
        StorageCandidateKind::StrayDirectory => candidate.root_path.as_path(),
        StorageCandidateKind::PrimaryArtifact => {
            return Err("primary artifacts use the primary-checkout apply lane".into());
        }
        StorageCandidateKind::PreparationEntry => {
            return Err("preparation cache entries use the preparation apply lane".into());
        }
    };
    let root_matches_layout = if storage_layout.is_direct() {
        candidate_root == storage_root
    } else {
        is_direct_child(&candidate_root, &storage_root)
    };
    if !root_matches_layout {
        return Err("reviewed root is outside the selected storage layout".into());
    }
    if candidate.kind == StorageCandidateKind::StrayDirectory
        && !is_direct_child(
            &normalise(&candidate.path),
            &normalise(&candidate.root_path),
        )
    {
        return Err("stray directory is not a direct child of its reviewed root".into());
    }
    // Session creation/adoption/removal use this same repository-wide lock.
    // Take it before rechecking ownership and the root marker so a start that
    // has passed its own final claim cannot race the last bookkeeping unlink.
    // Stray checkouts need the same exclusion: worktree-add may be between
    // creating its `.git` pointer and registering the checkout in Git.
    let _lifecycle_claim = match candidate.kind {
        StorageCandidateKind::EmptyRoot | StorageCandidateKind::StrayDirectory => Some(
            crate::file_lock::acquire_repository_lifecycle_lock(&candidate.repository_root)
                .map_err(|error| format!("cannot acquire repository lifecycle lock: {error}"))?,
        ),
        _ => None,
    };
    let observation = read_marker(current_marker_root);
    let Some(marker) = observation.marker else {
        return Err("ownership marker disappeared or became unreadable".into());
    };
    let Some(marker_bytes) = observation.bytes.as_deref() else {
        return Err("ownership marker could not be hashed".into());
    };
    let observed_digest = format!("{:x}", Sha256::digest(marker_bytes));
    if observed_digest != candidate.marker_sha256
        || marker.repository_key != candidate.repository_key
        || marker.repository_root != candidate.repository_root
    {
        return Err("ownership marker changed since the reviewed plan".into());
    }
    match candidate.kind {
        StorageCandidateKind::OrphanRoot => {
            if is_real_directory(&candidate.repository_root) {
                return Err("owning repository reappeared".into());
            }
            // Re-checked at removal: an archive may have appeared since review.
            if let Some(reason) = crate::gc::orphan_root_archive_refusal(&candidate.path) {
                return Err(reason);
            }
            remove_candidate_tree(&candidate.path, Some(WORKTREE_ROOT_MARKER))
        }
        StorageCandidateKind::StrayDirectory => {
            if has_git_marker(&candidate.path) != candidate.git_marker {
                return Err("stray directory Git marker changed since the reviewed plan".into());
            }
            if !is_real_directory(&candidate.repository_root) {
                return Err("owning repository disappeared; review a new plan".into());
            }
            let sources = inspect_owner(&candidate.repository_root, &candidate.root_path)?;
            let path = normalise(&candidate.path);
            if sources.git_registered.contains(&path) {
                return Err("Git worktree registration appeared".into());
            }
            if sources.ledger_claimed.contains_key(&path) {
                return Err("session ledger claim appeared".into());
            }
            // A start reserves its destination before `git worktree add`
            // registers it, outside the lifecycle claim held here.
            if crate::start_reservation::path_is_reserved(
                &candidate.repository_root,
                &candidate.path,
            ) {
                return Err("a running broker start has reserved this checkout path".into());
            }
            if !is_real_directory(&candidate.path) {
                return Err("stray directory disappeared or is no longer a real directory".into());
            }
            remove_candidate_tree(&candidate.path, None)
        }
        StorageCandidateKind::EmptyRoot => {
            if !is_real_directory(&candidate.repository_root) {
                return Err("owning repository disappeared; review a new plan".into());
            }
            let sources = inspect_owner(&candidate.repository_root, &candidate.path)?;
            if let Some(reason) = sources.empty_root_retention_reason(&candidate.path) {
                return Err(format!(
                    "durable worktree-root binding recheck refused removal: {reason}"
                ));
            }
            if !sources.git_registered.is_empty() {
                return Err("Git worktree registration appeared".into());
            }
            if sources.has_unretired_claim() {
                return Err("a session now claims a worktree under this root".into());
            }
            remove_empty_root(&candidate.path)
        }
        StorageCandidateKind::PrimaryArtifact => {
            unreachable!("primary artifacts are rejected before host-root matching")
        }
        StorageCandidateKind::PreparationEntry => {
            Err("preparation cache entries use the preparation apply lane".into())
        }
    }
}

pub(super) fn apply_primary_candidate(candidate: &StoragePrimaryCandidate) -> Result<u64, String> {
    if !is_enrolled_primary_checkout(&candidate.checkout_path) {
        return Err("primary checkout is no longer enrolled".into());
    }
    let repo = GitRepo::discover(&candidate.checkout_path)
        .map_err(|error| format!("cannot inspect primary checkout: {error}"))?;
    let main_root = repo
        .main_root()
        .map_err(|error| format!("cannot resolve primary checkout root: {error}"))?;
    if normalise(&main_root) != normalise(&candidate.checkout_path) {
        return Err("primary checkout no longer resolves to its reviewed Git main root".into());
    }
    let dirty_paths = repo
        .dirty_paths()
        .map_err(|error| format!("cannot inspect primary checkout dirtiness: {error}"))?;
    if !dirty_paths.is_empty() {
        return Err(format!(
            "primary checkout is dirty; refusing the whole checkout ({} path(s))",
            dirty_paths.len()
        ));
    }
    let name = candidate.name.strip_prefix("./").unwrap_or(&candidate.name);
    if name.is_empty() {
        return Err("primary artifact name is empty".into());
    }
    let current_policy = crate::load_retention_policy(&candidate.checkout_path)
        .map_err(|error| format!("cannot load primary checkout retention policy: {error}"))?;
    if !is_artefact_directory_with_extras(name, &current_policy.artefact_directories) {
        return Err("primary artifact is no longer in the configured regenerable catalog".into());
    }
    if !repo.path_is_ignored(name) {
        return Err("primary artifact is no longer ignored by Git".into());
    }
    if repo
        .is_tracked(name)
        .map_err(|error| format!("cannot determine whether primary artifact is tracked: {error}"))?
    {
        return Err("primary artifact contains tracked files".into());
    }
    if !is_direct_child(
        &normalise(&candidate.path),
        &normalise(&candidate.checkout_path),
    ) {
        return Err("primary artifact is not a direct child of its reviewed checkout".into());
    }
    remove_candidate_tree(&candidate.path, None)
}

fn remove_candidate_tree(path: &Path, witness: Option<&str>) -> Result<u64, String> {
    if !is_real_directory(path) {
        return Err("candidate is no longer a real directory".into());
    }
    let tree = PinnedTreeRemoval::open(path).map_err(|error| error.to_string())?;
    // Reporting-only logical lengths observed by the guarded unlink walk;
    // this does not claim physical disk space recovered or require a prewalk.
    match tree.remove_with_observed_file_bytes(witness, None) {
        Ok((TreeRemoval::Complete, bytes)) => Ok(bytes),
        Ok((TreeRemoval::Interrupted, _)) => Err("directory removal was interrupted".into()),
        Err(error) => Err(error.source.to_string()),
    }
}
