//! Activating a downloaded payload.

use super::*;

pub(super) fn activate_payload_with_completion(
    payload: &Path,
    receipt: &InstallReceipt,
    version: &str,
    manifest_sha256: &str,
    update_lock: &RuntimeUpdateLock,
    completion: impl FnOnce() -> Result<(), String>,
) -> Result<(PathBuf, Option<PathBuf>, Vec<serde_json::Value>), String> {
    receipt.validate().map_err(|error| error.to_string())?;
    validate_digest(manifest_sha256, "manifest")?;
    verify_payload(payload, version)?;
    fs::create_dir_all(&receipt.versions_dir)
        .map_err(|error| format!("create {}: {error}", receipt.versions_dir.display()))?;

    let bundle_name = format!("v{version}-{}", &manifest_sha256[..12]);
    let final_bundle = receipt.versions_dir.join(&bundle_name);
    if final_bundle.exists() {
        verify_existing_bundle(payload, &final_bundle)?;
    } else {
        let staging = receipt
            .versions_dir
            .join(format!(".staging-{bundle_name}-{}", std::process::id()));
        if staging.exists() {
            fs::remove_dir_all(&staging)
                .map_err(|error| format!("clear stale staging {}: {error}", staging.display()))?;
        }
        fs::create_dir(&staging)
            .map_err(|error| format!("create staging {}: {error}", staging.display()))?;
        for binary in ["aethyme", "aethyme-engine-cli"] {
            let destination = staging.join(binary);
            fs::copy(payload.join(binary), &destination)
                .map_err(|error| format!("stage {binary}: {error}"))?;
            fs::set_permissions(&destination, fs::Permissions::from_mode(0o755))
                .map_err(|error| format!("make staged {binary} executable: {error}"))?;
            fs::File::open(&destination)
                .and_then(|file| file.sync_all())
                .map_err(|error| format!("sync staged {binary}: {error}"))?;
        }
        fs::write(
            staging.join("manifest.sha256"),
            format!("{manifest_sha256}\n"),
        )
        .map_err(|error| format!("write staged manifest digest: {error}"))?;
        verify_payload(&staging, version)?;
        fs::rename(&staging, &final_bundle)
            .map_err(|error| format!("publish staged bundle: {error}"))?;
        sync_directory(&receipt.versions_dir)?;
    }

    let relative_target = PathBuf::from("versions").join(&bundle_name);
    let old_selector = read_selector_link(&receipt.current_link)?;
    if let Some(old) = &old_selector
        && old.target != relative_target
    {
        atomic_symlink(&old.target, &receipt.previous_link).map_err(|error| error.to_string())?;
    }
    let published_selector = publish_current_selector(
        receipt,
        update_lock,
        &relative_target,
        old_selector.as_ref(),
        || atomic_symlink(&relative_target, &receipt.current_link),
    )?;

    let mut gc_service_refresh = Vec::new();
    let post_switch = (|| {
        ensure_public_links(receipt)?;
        verify_public_pair(receipt, version)?;
        // Rebind GC services to the new pair before their old bundle can go;
        // a service launchd may still run keeps its bundle this time.
        let (protected, outcomes) = refresh_gc_services(receipt, &final_bundle);
        gc_service_refresh = outcomes;
        cleanup_old_bundles_keeping(receipt, &protected)?;
        completion()
    })();
    if let Err(error) = post_switch {
        let recovery = restore_selector_if_still_owned(
            receipt,
            update_lock,
            &published_selector,
            old_selector.as_ref(),
        );
        return Err(format!(
            "activation failed after selector switch: {error}; {recovery}"
        ));
    }

    let rollback_bundle = fs::read_link(&receipt.previous_link)
        .ok()
        .map(|path| receipt.managed_root.join(path));
    Ok((final_bundle, rollback_bundle, gc_service_refresh))
}

/// Refresh the macOS GC sweep services and the host janitor service bound to
/// this installation; never fails the update. Returns the bundles cleanup
/// must keep and each outcome.
#[cfg(target_os = "macos")]
fn refresh_gc_services(
    receipt: &InstallReceipt,
    bundle: &Path,
) -> (Vec<std::ffi::OsString>, Vec<serde_json::Value>) {
    let refresh =
        crate::gc_sweep_service::refresh_for_update(&receipt.managed_root, &bundle.join("aethyme"));
    let mut outcomes: Vec<serde_json::Value> = refresh
        .outcomes
        .iter()
        .filter_map(|outcome| serde_json::to_value(outcome).ok())
        .collect();
    let mut protected = refresh.protected_bundles;
    // The machine-wide host janitor service is pinned the same way.
    let (janitor_protected, janitor_outcome) = crate::host_janitor::service::refresh_for_update(
        &receipt.managed_root,
        &bundle.join("aethyme"),
    );
    protected.extend(janitor_protected);
    outcomes.extend(janitor_outcome);
    (protected, outcomes)
}

#[cfg(not(target_os = "macos"))]
fn refresh_gc_services(
    _receipt: &InstallReceipt,
    _bundle: &Path,
) -> (Vec<std::ffi::OsString>, Vec<serde_json::Value>) {
    (Vec::new(), Vec::new())
}
