//! Applying a reviewed plan, which removes what it names.

use super::*;

/// Apply exactly one reviewed host storage plan. The digest is checked against
/// a fresh, read-only inventory before any candidate is touched.
pub fn storage_apply(
    path_inside_repo: &Path,
    confirm: &str,
) -> Result<StorageApplyReport, StorageError> {
    let context = capture_storage_context_for_path(path_inside_repo)?;
    storage_apply_with_context(path_inside_repo, confirm, &context)
}

pub(crate) fn storage_apply_with_context(
    path_inside_repo: &Path,
    confirm: &str,
    context: &crate::broker::BrokerStorageContext,
) -> Result<StorageApplyReport, StorageError> {
    if !is_sha256(confirm) {
        return Err(StorageError::ConfirmationNotSha256);
    }
    let checkout = GitRepo::discover(path_inside_repo)?;
    let main_root = checkout.main_root()?;
    validate_storage_context(&main_root, context)?;
    let storage_layout = storage_layout_with_context(&main_root, context)?;
    let (policy, warnings) = host_policy(&main_root);
    let mut records = crate::measurement::load_size_records(&main_root);
    let preparation_cache_root_binding =
        context
            .preparation_cache_root_binding()
            .map_err(|error| StorageError::Unavailable {
                reason: format!("captured preparation-cache root is unavailable: {error}"),
            })?;
    let worktree_volume_cache_bindings =
        worktree_volume_cache_bindings_for_context(&main_root, context)?;
    let preparation_cache_root = preparation_cache_root_binding
        .as_ref()
        .map(|binding| binding.path.clone());
    let mut enumerate_children = preparation_live_root_children;
    let mut additional_worktree_volume_cache_bindings = Vec::new();
    let plan = build_apply_plan(
        &main_root,
        &storage_layout,
        preparation_cache_root.as_deref(),
        preparation_cache_root_binding
            .as_ref()
            .and_then(|binding| binding.identity.as_deref()),
        preparation_cache_root_binding
            .as_ref()
            .and_then(|binding| binding.instance_nonce.as_deref()),
        policy.orphan_worktree_roots_days,
        warnings,
        &mut records,
        &worktree_volume_cache_bindings,
        context.host_resource_db_path.as_deref(),
        &mut additional_worktree_volume_cache_bindings,
        &mut enumerate_children,
    )?;
    if let Some(binding) = preparation_cache_root_binding.as_ref() {
        binding
            .validate()
            .map_err(|error| StorageError::Unavailable {
                reason: format!(
                    "captured preparation-cache root changed during apply planning: {error}"
                ),
            })?;
    }
    if !plan.digest.eq_ignore_ascii_case(confirm) {
        return Err(StorageError::ConfirmationMismatch);
    }

    let mut cache_bindings = preparation_cache_root_binding
        .into_iter()
        .collect::<Vec<_>>();
    cache_bindings.extend(worktree_volume_cache_bindings);
    let mut verified_worktree_cache_paths = worktree_volume_cache_paths(&cache_bindings);
    verified_worktree_cache_paths.extend(worktree_volume_cache_paths(
        &additional_worktree_volume_cache_bindings,
    ));
    let live_roots = preparation_live_roots(
        &main_root,
        &plan.primary_checkouts,
        &plan.roots,
        &verified_worktree_cache_paths,
    )?;
    // Additional roots only make their reserved child safe to recognize while
    // resolving liveness. They never enter `cache_bindings`, which is the set
    // that authorizes preparation-cache candidates for deletion.
    for binding in &additional_worktree_volume_cache_bindings {
        binding
            .validate()
            .map_err(|error| StorageError::Unavailable {
                reason: format!(
                    "additional worktree-volume preparation-cache root changed during apply: {error}"
                ),
            })?;
    }

    let mut applied = Vec::new();
    let mut failures = Vec::new();
    for candidate in &plan.candidates {
        match apply_candidate(candidate, &storage_layout) {
            Ok(reclaimed_bytes) => applied.push(StorageAppliedItem {
                kind: candidate.kind,
                path: candidate.path.clone(),
                reclaimed_bytes,
            }),
            Err(reason) => failures.push(StorageApplyFailure {
                kind: candidate.kind,
                path: candidate.path.clone(),
                reason,
            }),
        }
    }
    for candidate in &plan.preparation_candidates {
        let binding = cache_bindings
            .iter()
            .filter(|binding| candidate.path.starts_with(&binding.path))
            .max_by_key(|binding| binding.path.components().count());
        let result = match (binding, context.host_resource_db_path.as_deref()) {
            (Some(binding), Some(resource_db_path)) => {
                match binding.validate() {
                    Ok(()) => apply_preparation_candidate_with_binding(
                        candidate,
                        &live_roots,
                        resource_db_path,
                        binding,
                    ),
                    Err(error) => Err(format!(
                        "captured preparation-cache root changed before removal: {error}"
                    )),
                }
            }
            (None, _) => Err(
                "no captured preparation-cache root authorizes this entry; it was retained".into(),
            ),
            (_, None) => Err(
                "the captured host resource database path is unavailable; the cache entry was retained"
                    .into(),
            ),
        };
        match result {
            Ok(reclaimed_bytes) => applied.push(StorageAppliedItem {
                kind: StorageCandidateKind::PreparationEntry,
                path: candidate.path.clone(),
                reclaimed_bytes,
            }),
            Err(reason) => failures.push(StorageApplyFailure {
                kind: StorageCandidateKind::PreparationEntry,
                path: candidate.path.clone(),
                reason,
            }),
        }
    }
    for candidate in &plan.primary_candidates {
        match apply_primary_candidate(candidate) {
            Ok(reclaimed_bytes) => applied.push(StorageAppliedItem {
                kind: StorageCandidateKind::PrimaryArtifact,
                path: candidate.path.clone(),
                reclaimed_bytes,
            }),
            Err(reason) => failures.push(StorageApplyFailure {
                kind: StorageCandidateKind::PrimaryArtifact,
                path: candidate.path.clone(),
                reason,
            }),
        }
    }
    let reclaimed_bytes = applied.iter().fold(0_u64, |total, item| {
        total.saturating_add(item.reclaimed_bytes)
    });
    let complete = failures.is_empty();
    Ok(StorageApplyReport {
        schema_version: STORAGE_PLAN_SCHEMA_VERSION,
        digest: confirm.to_ascii_lowercase(),
        complete,
        applied,
        failures,
        reclaimed_bytes,
        recovery_action: (!complete).then(|| "aethyme broker gc storage plan".into()),
    })
}
