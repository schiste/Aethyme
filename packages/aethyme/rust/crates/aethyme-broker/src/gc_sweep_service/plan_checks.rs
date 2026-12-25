//! Whether a stored plan and its runtime still hold.

use super::*;

pub(super) fn valid_hex_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn validate_plan(
    plan: &Plan,
    bytes: &[u8],
    home: &Path,
    uuid: &str,
    uid: u32,
) -> io::Result<()> {
    crate::store::repository_identity::validate_uuid_v4(uuid).map_err(io::Error::other)?;
    let directory = expected_directory(home, uuid);
    let versions_directory = plan.managed_root.join("versions");
    let label = format!("com.aethyme.gc-sweep.{uuid}");
    if plan.schema != PLAN_SCHEMA
        || plan.repository_uuid != uuid
        || plan.home != home
        || plan.uid != uid
        || plan.directory != directory
        || plan.receipt_path != directory.join("last-pass.json")
        || plan.label != label
        || plan.unit_path != home.join(UNIT_DIRECTORY).join(format!("{label}.plist"))
        || plan.interval_seconds != SERVICE_INTERVAL_SECONDS
        || !valid_hex_digest(&plan.generation)
        || !valid_hex_digest(&plan.digest)
        || !valid_hex_digest(&plan.router_sha256)
        || !valid_hex_digest(&plan.engine_sha256)
        || plan.router.file_name().and_then(|name| name.to_str()) != Some("aethyme")
        || plan.engine.file_name().and_then(|name| name.to_str()) != Some("aethyme-engine-cli")
        || plan.router.parent() != Some(plan.version_directory.as_path())
        || plan.engine.parent() != Some(plan.version_directory.as_path())
        || plan.version_directory.parent() != Some(versions_directory.as_path())
        || plan.runtime_build_identity.split_whitespace().next()
            != Some(plan.runtime_version.as_str())
    {
        return Err(invalid(
            "installed GC service plan does not match its repository namespace",
        ));
    }
    if !plan.repository.is_absolute()
        || plan.repository.components().any(|component| {
            matches!(
                component,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
    {
        return Err(invalid(
            "installed GC service repository path is not canonical",
        ));
    }
    if generation(plan)? != plan.generation || unit_template(plan)?.is_none() {
        return Err(invalid("installed GC service generation or unit changed"));
    }
    let mut unsigned = plan.clone();
    unsigned.digest.clear();
    if digest(&serde_json::to_vec(&unsigned).map_err(io::Error::other)?) != plan.digest
        || serde_json::to_vec(plan).map_err(io::Error::other)? != bytes
    {
        return Err(invalid(
            "installed GC service plan digest or encoding changed",
        ));
    }
    Ok(())
}

pub(super) fn load(home: &Path, uuid: &str) -> io::Result<(Plan, Vec<u8>)> {
    let home = absolute_directory(home)?;
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return Err(invalid("GC sweep service requires a non-root user"));
    }
    let directory = expected_directory(&home, uuid);
    crate::pr_watch_service_install::lifecycle::check_directories(&home, &directory, uid, true)?;
    let bytes = crate::pr_watch_service_install::lifecycle::checked_file(
        &directory.join("plan.json"),
        uid,
    )?;
    let plan: Plan = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    validate_plan(&plan, &bytes, &home, uuid, uid)?;
    crate::pr_watch_service_install::lifecycle::check_directories(
        &home,
        &home.join(UNIT_DIRECTORY),
        uid,
        false,
    )?;
    let unit = crate::pr_watch_service_install::lifecycle::checked_file(&plan.unit_path, uid)?;
    if unit != plan.unit.as_bytes() {
        return Err(invalid("installed GC service unit changed"));
    }
    Ok((plan, bytes))
}

pub(super) fn verify_runtime(plan: &Plan) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt as _;

    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    let runtime = RuntimePair {
        managed_root: plan.managed_root.clone(),
        version_directory: plan.version_directory.clone(),
        runtime_version: plan.runtime_version.clone(),
        runtime_build_identity: plan.runtime_build_identity.clone(),
        router: plan.router.clone(),
        engine: plan.engine.clone(),
        router_sha256: plan.router_sha256.clone(),
        engine_sha256: plan.engine_sha256.clone(),
    };
    let fresh = runtime_pair(&plan.router)?;
    if fresh != runtime {
        return Err(invalid(
            "installed GC service runtime pair is stale or changed",
        ));
    }
    if fs::canonicalize(&plan.router)? != plan.router
        || fs::canonicalize(&plan.engine)? != plan.engine
    {
        return Err(invalid("installed GC runtime path is no longer canonical"));
    }
    for path in [&plan.router, &plan.engine] {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file() || metadata.uid() != uid || metadata.nlink() != 1 {
            return Err(invalid(
                "installed GC runtime binary identity is not protected",
            ));
        }
    }
    Ok(())
}
