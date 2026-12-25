//! Building the storage plan.

use super::*;

/// Build the host inventory for the repository containing `path_inside_repo`.
/// This function performs no broker-store creation, migration, lease refresh,
/// or ownership-changing filesystem writes. It may persist one bounded size
/// measurement when the routine policy permits it.
pub fn storage_plan(path_inside_repo: &Path) -> Result<StoragePlan, StorageError> {
    let context = capture_storage_context_for_path(path_inside_repo)?;
    storage_plan_with_context(path_inside_repo, &context)
}

pub(crate) fn storage_plan_with_context(
    path_inside_repo: &Path,
    context: &crate::broker::BrokerStorageContext,
) -> Result<StoragePlan, StorageError> {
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
        .map(|binding| binding.path.as_path());
    let preparation_cache_root_identity = preparation_cache_root_binding
        .as_ref()
        .and_then(|binding| binding.identity.as_deref());
    let preparation_cache_root_nonce = preparation_cache_root_binding
        .as_ref()
        .and_then(|binding| binding.instance_nonce.as_deref());
    let mut enumerate_children = preparation_live_root_children;
    let mut additional_worktree_volume_cache_bindings = Vec::new();
    let plan = build_plan(
        &main_root,
        &storage_layout,
        preparation_cache_root,
        preparation_cache_root_identity,
        preparation_cache_root_nonce,
        policy.orphan_worktree_roots_days,
        warnings.clone(),
        crate::SizeScan::Recorded,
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
                reason: format!("captured preparation-cache root changed during planning: {error}"),
            })?;
    }
    if warnings.is_empty() {
        warm_one_storage_size_record(&main_root, &plan, &policy, &mut records);
    }
    Ok(plan)
}

/// Rebuild the safety decision used by apply without recursively sizing every
/// enrolled tree. Candidate eligibility and confirmation bind filesystem,
/// Git, ledger, marker, and policy facts; byte estimates are reporting-only.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_apply_plan<F>(
    main_root: &Path,
    storage_layout: &StorageRootLayout,
    preparation_cache_root: Option<&Path>,
    preparation_cache_root_identity: Option<&[u8]>,
    preparation_cache_root_nonce: Option<&str>,
    orphan_worktree_roots_days: u32,
    warnings: Vec<String>,
    records: &mut crate::measurement::SizeRecords,
    worktree_volume_cache_bindings: &[crate::broker::PreparationCacheRootBinding],
    host_resource_db_path: Option<&Path>,
    additional_worktree_volume_cache_bindings: &mut Vec<crate::broker::PreparationCacheRootBinding>,
    enumerate_children: &mut F,
) -> Result<StoragePlan, StorageError>
where
    F: FnMut(&Path) -> Result<Vec<PathBuf>, StorageError>,
{
    build_plan(
        main_root,
        storage_layout,
        preparation_cache_root,
        preparation_cache_root_identity,
        preparation_cache_root_nonce,
        orphan_worktree_roots_days,
        warnings,
        crate::SizeScan::Recorded,
        records,
        worktree_volume_cache_bindings,
        host_resource_db_path,
        additional_worktree_volume_cache_bindings,
        enumerate_children,
    )
}

// Keep the captured preparation-cache identity components explicit here: the
// plan separately records the optional path, directory identity, and nonce.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_plan<F>(
    main_root: &Path,
    storage_layout: &StorageRootLayout,
    preparation_cache_root: Option<&Path>,
    preparation_cache_root_identity: Option<&[u8]>,
    preparation_cache_root_nonce: Option<&str>,
    orphan_worktree_roots_days: u32,
    mut warnings: Vec<String>,
    scan: crate::SizeScan,
    records: &mut crate::measurement::SizeRecords,
    worktree_volume_cache_bindings: &[crate::broker::PreparationCacheRootBinding],
    host_resource_db_path: Option<&Path>,
    additional_worktree_volume_cache_bindings: &mut Vec<crate::broker::PreparationCacheRootBinding>,
    enumerate_children: &mut F,
) -> Result<StoragePlan, StorageError>
where
    F: FnMut(&Path) -> Result<Vec<PathBuf>, StorageError>,
{
    let storage_root = normalise(&absolute_path(main_root, storage_layout.path()));
    let evaluated_at = now_ms();
    let paths = storage_root_entries(&storage_root, storage_layout)?;
    let this_repository = ThisRepository::observe(main_root).ok();
    let additional_cache_bindings = discover_additional_worktree_cache_bindings(
        main_root,
        &paths,
        host_resource_db_path,
        worktree_volume_cache_bindings,
        this_repository.as_ref(),
    );
    let mut verified_worktree_cache_paths =
        worktree_volume_cache_paths(worktree_volume_cache_bindings);
    verified_worktree_cache_paths.extend(worktree_volume_cache_paths(&additional_cache_bindings));

    let mut roots = Vec::with_capacity(paths.len());
    let mut candidates = Vec::new();
    // Read-only: a root with no marker is only told whether this repository
    // can prove it owns it, and how to record that (#257).
    for path in paths {
        let mut root = inspect_root(
            &path,
            evaluated_at,
            orphan_worktree_roots_days,
            scan,
            records,
            &verified_worktree_cache_paths,
        );
        if root.marker_status == StorageMarkerStatus::Missing
            && let Some(this_repository) = &this_repository
        {
            root.blockers
                .push(match attribute_root(&root.path, this_repository) {
                    Attribution::ThisRepository { .. } => "its Git worktrees are registered in this repository; record that ownership with `aethyme broker gc storage attribute --apply`, then review a new plan".into(),
                    Attribution::Unattributable(reason) => format!(
                        "not attributable to this repository: {reason}. Run `aethyme broker gc storage attribute` from the repository that owns it, or see what its worktrees hold with `aethyme broker advanced worktrees`"
                    ),
                });
        }
        candidates.extend(candidates_for_root(&root, orphan_worktree_roots_days));
        roots.push(root);
    }
    candidates.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.kind.as_str().cmp(right.kind.as_str()))
    });
    let (primary_checkouts, primary_candidates) =
        inspect_primary_checkouts(main_root, &roots, scan, records);
    // Live roots come from the worktree container, but the cache itself is
    // resolved beside the host resource database by preparation.rs. These
    // locations can differ when the repository overrides worktree placement.
    let live_roots = preparation_live_roots_with_reader(
        main_root,
        &primary_checkouts,
        &roots,
        &verified_worktree_cache_paths,
        enumerate_children,
    )?;
    let has_preparation_cache_stores =
        preparation_cache_root.is_some() || !worktree_volume_cache_bindings.is_empty();
    let preparation_liveness = if has_preparation_cache_stores {
        resolve_preparation_liveness(&live_roots)
    } else {
        PreparationCacheLiveness::Known(BTreeSet::new())
    };
    if has_preparation_cache_stores
        && matches!(&preparation_liveness, PreparationCacheLiveness::Unknown)
    {
        warnings.push(
            "checkout preparation liveness could not be verified during the bounded plan-wide check; every preparation-cache entry was retained".into(),
        );
    }
    let mut preparation_entries = Vec::new();
    let mut preparation_candidates = Vec::new();
    if let Some(cache_root) = preparation_cache_root {
        let (entries, candidates) = inspect_preparation_cache_with_liveness(
            cache_root,
            &preparation_liveness,
            scan,
            records,
        );
        preparation_entries.extend(entries);
        preparation_candidates.extend(candidates);
    } else {
        warnings.push(
            "the captured host resource database path is unavailable, so preparation cache entries were retained"
                .into(),
        );
    }
    for binding in worktree_volume_cache_bindings {
        binding
            .validate()
            .map_err(|error| StorageError::Unavailable {
                reason: format!("captured worktree-volume preparation-cache root changed: {error}"),
            })?;
        let (entries, candidates) = inspect_preparation_cache_with_liveness(
            &binding.path,
            &preparation_liveness,
            scan,
            records,
        );
        preparation_entries.extend(entries);
        preparation_candidates.extend(candidates);
    }
    let digest = decision_digest(
        &storage_root,
        DecisionRootMetadata {
            storage_root_layout: storage_layout.digest_tag(),
            preparation_cache_root_identity,
            preparation_cache_root_nonce,
            worktree_volume_cache_bindings,
            additional_worktree_volume_cache_bindings: &additional_cache_bindings,
        },
        orphan_worktree_roots_days,
        &candidates,
        &primary_candidates,
        &preparation_candidates,
    );
    let summary = summarise(
        &roots,
        &candidates,
        &primary_checkouts,
        &primary_candidates,
        &preparation_entries,
        &preparation_candidates,
    );
    let recovery_archives = inspect_recovery_archives(&storage_root, scan, records);
    *additional_worktree_volume_cache_bindings = additional_cache_bindings;
    Ok(StoragePlan {
        schema_version: STORAGE_PLAN_SCHEMA_VERSION,
        evaluated_at,
        storage_root,
        orphan_worktree_roots_days,
        digest,
        roots,
        candidates,
        primary_checkouts,
        primary_candidates,
        preparation_entries,
        preparation_candidates,
        summary,
        warnings,
        recovery_archives,
    })
}
