//! Publish the staged database.

use super::*;

pub(super) fn recover_published_stage_link(
    repo_root: &Path,
    paths: &DbPaths,
) -> Result<BrokerStore, BrokerError> {
    let header = read_header(paths)?;
    let binding = header
        .binding
        .as_ref()
        .ok_or_else(|| refusal("a prior stage collides with an existing legacy database"))?;
    if binding.state == RepositoryWorktreeBindingState::LegacyUnbound {
        return Err(refusal(
            "a prior stage collides with an existing legacy database",
        ));
    }
    let base = capture_identity_base(repo_root, &paths.final_path)?;
    let identity = validate_binding_identity(binding, &base)?;
    if header.floor.unwrap_or_default() < 54 {
        return Err(refusal(
            "published fresh database is below compatibility floor 54",
        ));
    }
    let verified = verify_database(
        paths,
        &paths.final_path,
        &base,
        DatabaseProof::PublishedStageLink { expected_links: 2 },
    )?;
    if verified.identity != identity {
        return Err(refusal(
            "published database identity changed during recovery",
        ));
    }
    check_sidecars(&paths.stage_path, false)?;
    check_sidecars(&paths.final_path, false)?;
    let stage = verify_named_file(&paths.stage_path, verified.inode, 2, "published stage link")?;
    let final_meta = verify_named_file(
        &paths.final_path,
        verified.inode,
        2,
        "published final database",
    )?;
    if !same_inode(&stage, &final_meta) {
        return Err(refusal(
            "final database and prior stage are different files",
        ));
    }
    verify_parent(paths)?;
    fs::remove_file(&paths.stage_path).map_err(|source| io_error(&paths.stage_path, source))?;
    sync_directory(&paths.parent_path, paths.parent_identity)?;
    verify_named_file(
        &paths.final_path,
        verified.inode,
        1,
        "published final database",
    )?;
    check_sidecars(&paths.final_path, false)?;
    open_verified_current(
        &paths.final_path,
        &paths.logical_path,
        &identity,
        &paths.binding_scope,
    )
}

pub(super) fn publish_verified_stage(
    paths: &DbPaths,
    base: &IdentityBase,
    verified: &VerifiedDatabase,
) -> Result<BrokerStore, BrokerError> {
    verify_parent(paths)?;
    let stage = verify_named_file(&paths.stage_path, verified.inode, 1, "fresh database stage")?;
    if stage.len() > FRESH_DATABASE_MAX_BYTES {
        return Err(refusal("fresh database stage exceeds the 64 MiB cap"));
    }
    if lstat_optional(&paths.final_path)?.is_some() {
        return refuse_final_name_collision();
    }
    match fs::hard_link(&paths.stage_path, &paths.final_path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return refuse_final_name_collision();
        }
        Err(source) => return Err(io_error(&paths.final_path, source)),
    }

    let stage_after =
        verify_named_file(&paths.stage_path, verified.inode, 2, "fresh database stage")?;
    let final_after = verify_named_file(
        &paths.final_path,
        verified.inode,
        2,
        "published final database",
    )?;
    if !same_inode(&stage_after, &final_after) {
        return Err(refusal(
            "published database does not match the verified stage inode",
        ));
    }
    sync_directory(&paths.parent_path, paths.parent_identity)?;

    let published = verify_database(
        paths,
        &paths.final_path,
        base,
        DatabaseProof::PublishedUnbound { expected_links: 2 },
    )?;
    if published.identity != verified.identity {
        return Err(refusal(
            "published database identity differs from the verified stage",
        ));
    }
    let stage_again = verify_named_file(
        &paths.stage_path,
        published.inode,
        2,
        "fresh database stage",
    )?;
    if !same_inode(&stage_again, &final_after) {
        return Err(refusal(
            "stage changed before its final link could be removed",
        ));
    }
    check_sidecars(&paths.stage_path, false)?;
    fs::remove_file(&paths.stage_path).map_err(|source| io_error(&paths.stage_path, source))?;
    sync_directory(&paths.parent_path, paths.parent_identity)?;
    verify_named_file(
        &paths.final_path,
        published.inode,
        1,
        "published final database",
    )?;
    check_sidecars(&paths.final_path, false)?;
    open_verified_current(
        &paths.final_path,
        &paths.logical_path,
        &published.identity,
        &paths.binding_scope,
    )
}

fn refuse_final_name_collision<T>() -> Result<T, BrokerError> {
    Err(refusal(
        "a database already occupies the final name; the verified stage is retained for explicit recovery",
    ))
}
