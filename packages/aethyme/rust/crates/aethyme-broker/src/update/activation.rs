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
    let old_fallback = read_selector_link(&receipt.previous_link)?;
    let published_selector = publish_current_selector(
        receipt,
        update_lock,
        &relative_target,
        old_selector.as_ref(),
        || atomic_symlink(&relative_target, &receipt.current_link),
    )?;

    let mut published_fallback = None;
    let post_switch = (|| {
        ensure_public_links(receipt)?;
        verify_public_pair(receipt, version)?;
        if let Some(old) = &old_selector
            && old.target != relative_target
        {
            if read_selector_link(&receipt.previous_link)? != old_fallback {
                return Err("rollback selector changed during activation".into());
            }
            match atomic_symlink(&old.target, &receipt.previous_link) {
                Ok(link) => published_fallback = Some(link),
                Err(error) => {
                    // A directory sync can fail after publishing the link.
                    published_fallback = error.published;
                    return Err(error.message);
                }
            }
        }
        completion()
    })();
    if let Err(error) = post_switch {
        let recovery = restore_selector_if_still_owned(
            receipt,
            update_lock,
            &published_selector,
            old_selector.as_ref(),
        );
        let mut failure = format!("activation failed after selector switch: {error}; {recovery}");
        if let Some(link) = published_fallback
            && let Err(reason) = symlinks::restore_fallback(receipt, &link, old_fallback.as_ref())
        {
            failure.push_str(&format!("; rollback selector recovery failed: {reason}"));
        }
        return Err(failure);
    }

    // Completion commits the new installation. Only now may services move and
    // the older fallback disappear. A pruning failure can be retried later.
    let (protected, gc_service_refresh) = refresh_gc_services(receipt, &final_bundle);
    if let Err(error) = cleanup_old_bundles_keeping(receipt, &protected) {
        eprintln!("warning: update completed, old bundle cleanup failed: {error}");
    }
    let rollback_bundle = fs::read_link(&receipt.previous_link)
        .ok()
        .map(|path| receipt.managed_root.join(path));
    Ok((final_bundle, rollback_bundle, gc_service_refresh))
}

/// Refresh the macOS GC sweep, host janitor and PR watch services bound to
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
    // So is each repository's PR watch service.
    let (watch_protected, watch_outcomes) = crate::pr_watch_service_install::refresh_for_update(
        &receipt.managed_root,
        &bundle.join("aethyme"),
    );
    protected.extend(watch_protected);
    outcomes.extend(watch_outcomes);
    (protected, outcomes)
}

#[cfg(not(target_os = "macos"))]
fn refresh_gc_services(
    _receipt: &InstallReceipt,
    _bundle: &Path,
) -> (Vec<std::ffi::OsString>, Vec<serde_json::Value>) {
    (Vec::new(), Vec::new())
}
