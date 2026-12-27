//! Open the database of a verified repository.

use super::*;

/// Resolve and open the fixed parent before touching any sibling name.
/// The only missing parent this publisher creates is the repository's
/// direct `.aethyme` directory; an absent override parent is refused.
pub(in super::super) fn open_in_repo(
    repo_root: &Path,
    requested_db_path: &Path,
) -> Result<BrokerStore, BrokerError> {
    let paths = prepare_paths(repo_root, requested_db_path)?;
    let final_present = lstat_optional(&paths.final_path)?.is_some();
    let stage_present = lstat_optional(&paths.stage_path)?.is_some();

    if final_present && !stage_present {
        return open_existing(repo_root, &paths);
    }

    let _bootstrap_lock = acquire_bootstrap_lock(&paths)?;
    verify_parent(&paths)?;
    let final_present = lstat_optional(&paths.final_path)?.is_some();
    let stage_present = lstat_optional(&paths.stage_path)?.is_some();

    match (final_present, stage_present) {
        (true, true) => recover_published_stage_link(repo_root, &paths),
        (true, false) => open_existing_locked(repo_root, &paths, false),
        (false, true) => {
            let base = capture_identity_base(repo_root, &paths.final_path)?;
            let verified = verify_database(
                &paths,
                &paths.stage_path,
                &base,
                DatabaseProof::UnpublishedStage,
            )?;
            publish_verified_stage(&paths, &base, &verified)
        }
        (false, false) => {
            let base = capture_identity_base(repo_root, &paths.final_path)?;
            let identity = RepositoryRootIdentity {
                repository_root: base.repository_root.clone(),
                git_common_dir: base.git_common_dir.clone(),
                repository_key: base.repository_key.clone(),
                broker_db_path: base.broker_db_path.clone(),
                bootstrap_nonce: fresh_nonce(&paths.final_path)?,
            };
            let stage_identity = create_and_initialize_stage(&paths, &identity)?;
            let verified = verify_database(
                &paths,
                &paths.stage_path,
                &base,
                DatabaseProof::UnpublishedStage,
            )?;
            if !verified.identity.matches_fresh(&identity) || verified.inode != stage_identity {
                return Err(refusal("new stage identity changed during verification"));
            }
            // The stage remains as inspectable evidence on every uncertain
            // path, including collisions with a readable legacy database.
            publish_verified_stage(&paths, &base, &verified)
        }
    }
}

pub(in super::super) fn open_existing_for_explicit_recovery(
    repo_root: &Path,
    requested_db_path: &Path,
) -> Result<BrokerStore, BrokerError> {
    let paths = prepare_paths_for_explicit_recovery(repo_root, requested_db_path)?;
    if lstat_optional(&paths.final_path)?.is_none() {
        return Err(refusal(
            "explicit repository binding recovery requires an existing broker database",
        ));
    }
    if lstat_optional(&paths.stage_path)?.is_some() {
        return Err(refusal(
            "explicit repository binding recovery refuses an unfinished fresh database stage",
        ));
    }

    let _bootstrap_lock = acquire_bootstrap_lock(&paths)?;
    verify_parent(&paths)?;
    if lstat_optional(&paths.final_path)?.is_none() || lstat_optional(&paths.stage_path)?.is_some()
    {
        return Err(refusal(
            "broker database names changed while waiting for explicit recovery",
        ));
    }
    let header = read_header(&paths)?;
    if header.binding.is_none() {
        return Err(refusal(
            "explicit repository binding recovery requires a current schema-54 binding row",
        ));
    }
    let mut store = open_existing_locked(repo_root, &paths, false)?;
    store.binding_scope = Some(paths.binding_scope.clone());
    store.ensure_repository_binding_scope()?;
    Ok(store)
}
