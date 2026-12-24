//! Keeping and removing installed version bundles.

use super::*;

pub(super) fn verify_existing_bundle(payload: &Path, bundle: &Path) -> Result<(), String> {
    for binary in ["aethyme", "aethyme-engine-cli"] {
        if sha256_file(&payload.join(binary))? != sha256_file(&bundle.join(binary))? {
            return Err(format!(
                "existing bundle {} differs from reviewed payload",
                bundle.display()
            ));
        }
    }
    Ok(())
}

/// The bundle names `current` and `previous` select.
pub(super) fn selected_bundle_names(receipt: &InstallReceipt) -> Vec<std::ffi::OsString> {
    let mut selected = Vec::new();
    for link in [&receipt.current_link, &receipt.previous_link] {
        if let Ok(target) = fs::read_link(link)
            && let Some(name) = target.file_name()
        {
            selected.push(name.to_os_string());
        }
    }
    selected
}

#[cfg(test)]
pub(super) fn cleanup_old_bundles(receipt: &InstallReceipt) -> Result<(), String> {
    cleanup_old_bundles_keeping(receipt, &[])
}

/// Remove every unpinned bundle neither selector names, except `protected`
/// (bundles a scheduled service may still run).
pub(super) fn cleanup_old_bundles_keeping(
    receipt: &InstallReceipt,
    protected: &[std::ffi::OsString],
) -> Result<(), String> {
    let mut keep = selected_bundle_names(receipt);
    keep.extend(protected.iter().cloned());
    for entry in fs::read_dir(&receipt.versions_dir)
        .map_err(|error| format!("read {}: {error}", receipt.versions_dir.display()))?
    {
        let entry = entry.map_err(|error| format!("read version bundle: {error}"))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("inspect {}: {error}", entry.path().display()))?;
        if file_type.is_dir() && !file_type.is_symlink() && !keep.contains(&entry.file_name()) {
            let Ok(bundle_name) = entry.file_name().into_string() else {
                // Unknown entries are preserved, not treated as an update failure.
                continue;
            };
            match RuntimeBundlePin::try_acquire_exclusive_for_cleanup(
                &receipt.managed_root,
                &bundle_name,
            )
            .map_err(|error| format!("check runtime pin for {bundle_name}: {error}"))?
            {
                None | Some(RuntimeBundlePinAttempt::Busy) => {
                    continue;
                }
                Some(RuntimeBundlePinAttempt::Missing) => {}
                Some(RuntimeBundlePinAttempt::Acquired(pin)) => {
                    // The updater holds the exclusive installation lock here,
                    // so no resolver can create a new shared pin after this
                    // exclusive bundle claim is acquired.
                    pin.remove_pin_file().map_err(|error| {
                        format!(
                            "remove released runtime pin {}: {error}",
                            pin.pin_path().display()
                        )
                    })?;
                    fs::remove_dir_all(entry.path()).map_err(|error| {
                        format!("remove old bundle {}: {error}", entry.path().display())
                    })?;
                    drop(pin);
                    continue;
                }
            }
            fs::remove_dir_all(entry.path()).map_err(|error| {
                format!("remove old bundle {}: {error}", entry.path().display())
            })?;
        }
    }
    sync_directory(&receipt.versions_dir)
}
