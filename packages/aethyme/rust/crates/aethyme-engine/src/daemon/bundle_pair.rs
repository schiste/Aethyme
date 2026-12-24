//! The client side of the daemon socket.

use super::*;

/// Verify one candidate bundle's private paths, full router/engine build
/// identity, and stable executable contents. `Ok(None)` is an ordinary
/// identity mismatch; unsafe or unbounded observations are errors.
pub fn validate_runtime_bundle_pair(
    managed_root: &Path,
    bundle_name: &str,
    expected_identity: &str,
    budget: &mut RuntimeValidationBudget,
) -> Result<Option<RuntimeBundlePaths>, String> {
    validate_bundle_name(bundle_name).map_err(|error| error.to_string())?;
    validate_expected_identity(expected_identity)?;
    let managed_root_before = runtime_directory_identity(managed_root)?;
    let versions = managed_root.join("versions");
    let versions_before = runtime_directory_identity(&versions)?;
    let directory = versions.join(bundle_name);
    let directory_before = runtime_directory_identity(&directory)?;
    if directory.parent() != Some(versions.as_path()) {
        return Err("managed runtime candidate escaped its versions directory".into());
    }

    let router_path = directory.join("aethyme");
    let engine_path = directory.join("aethyme-engine-cli");
    let router_before =
        runtime_executable_identity(&router_path).map_err(|error| error.to_string())?;
    let engine_before =
        runtime_executable_identity(&engine_path).map_err(|error| error.to_string())?;
    if router_before.length > MAX_RUNTIME_BINARY_BYTES
        || engine_before.length > MAX_RUNTIME_BINARY_BYTES
    {
        return Err("managed runtime binary exceeds the identity budget".into());
    }

    if !probe_version_banner(&router_path, "aethyme", expected_identity, budget)? {
        return Ok(None);
    }
    if !probe_version_banner(
        &engine_path,
        "aethyme-engine-cli",
        expected_identity,
        budget,
    )? {
        return Ok(None);
    }

    let router_after_probe =
        runtime_executable_identity(&router_path).map_err(|error| error.to_string())?;
    let engine_after_probe =
        runtime_executable_identity(&engine_path).map_err(|error| error.to_string())?;
    if router_before != router_after_probe || engine_before != engine_after_probe {
        return Err("managed runtime pair changed during version verification".into());
    }
    let pair_bytes = router_before.length.saturating_add(engine_before.length);
    if pair_bytes > budget.remaining_binary_bytes() {
        return Err("managed runtime validation exceeded its byte budget".into());
    }
    budget.charge_binary_bytes(pair_bytes)?;
    let (router_sha256, _) = runtime_binary_digest(&router_path, router_before, budget)?;
    let (engine_sha256, _) = runtime_binary_digest(&engine_path, engine_before, budget)?;

    if runtime_directory_identity(managed_root)? != managed_root_before
        || runtime_directory_identity(&versions)? != versions_before
        || runtime_directory_identity(&directory)? != directory_before
    {
        return Err("managed runtime directory chain changed during verification".into());
    }

    Ok(Some(RuntimeBundlePaths {
        managed_root: managed_root.to_path_buf(),
        bundle_name: bundle_name.to_string(),
        directory,
        router_path,
        engine_path,
        router_sha256,
        engine_sha256,
    }))
}

pub(super) fn managed_root_identity(path: &Path) -> std::io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;

    validate_managed_root(path)?;
    let metadata = fs::symlink_metadata(path)?;
    Ok((metadata.dev(), metadata.ino()))
}

fn validate_expected_identity(expected: &str) -> Result<(), String> {
    if expected.is_empty()
        || expected.len() > 512
        || expected.bytes().any(|byte| byte.is_ascii_control())
        || expected.lines().count() != 1
    {
        return Err("managed runtime build identity is invalid or unbounded".into());
    }
    Ok(())
}
