//! Preparing the cache directory.

use super::*;

/// How long a gate may spend moving superseded units out of its managed
/// cache before it runs its command.
const MANAGED_CACHE_PRUNE_BUDGET: Duration = Duration::from_secs(5);

pub(super) fn prepare_managed_gate_cache_in(
    policy: Option<&ManagedGateCache>,
    repository: &str,
    progress: &dyn GateProgressSink,
    gate_name: &str,
    root: &Path,
    deferred_to: Option<&Path>,
) -> Result<Option<ManagedGateCacheRuntime>, std::io::Error> {
    let deferred_deletion = deferred_to.is_some();
    let Some(policy) = policy else {
        return Ok(None);
    };
    std::fs::create_dir_all(root)?;
    // The host cache is private; an adopted storage root is the owner's
    // directory (it holds other data), so only its `gates` is made private.
    if root
        .join(crate::storage_ledger::STORAGE_ROOT_MARKER)
        .is_file()
    {
        let gates = root.join("gates");
        std::fs::create_dir_all(&gates)?;
        crate::host_state::protect_host_state_path(&gates, true)?;
    } else {
        crate::host_state::protect_host_state_path(root, true)?;
    }
    let repository_root = root.join("gates").join(repository);
    std::fs::create_dir_all(&repository_root)?;
    let directory = repository_root.join(&policy.key);
    let usage_before = match directory_usage(&directory) {
        Ok(usage) => usage,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            crate::disk_headroom::DirectoryUsage::default()
        }
        Err(error) => return Err(error),
    };
    let bytes_before = usage_before.bytes;
    // Rebuilt units are counted after the build
    // (`count_units_rebuilt_after_prune`), whoever pruned.
    // Over its ceiling, first move superseded build units (earlier
    // generations of a unit nothing has read since its successor was built)
    // out of the tree, down to three quarters of the ceiling, so the next
    // build keeps what it uses. The in-band part only renames, within
    // MANAGED_CACHE_PRUNE_BUDGET; deletion is deferred. Rotate the whole tree
    // only when that did not bring it under the ceiling. This gate already
    // holds the cache's exclusive lease.
    let mut bytes_after_prune = bytes_before;
    if bytes_before > policy.max_bytes {
        let _span = crate::phase_telemetry::span("managed_cache_prune");
        let low_water = policy.max_bytes / 4 * 3;
        let staging = root.join(format!(
            ".aethyme-storage-evicting-{}-{}-pruned",
            std::process::id(),
            epoch_ms()
        ));
        let pruned = crate::cargo_target_prune::prune_superseded_units(
            &directory,
            &staging,
            bytes_before.saturating_sub(low_water),
            Instant::now() + MANAGED_CACHE_PRUNE_BUDGET,
        );
        bytes_after_prune = bytes_before.saturating_sub(pruned.bytes);
        crate::phase_telemetry::attach(
            "managed_cache_prune",
            serde_json::json!({
                "candidates": pruned.candidates,
                "units": pruned.units,
                "bytes": pruned.bytes,
                "deadline_stopped": pruned.deadline_stopped,
                "deletion_deferred": deferred_deletion,
            }),
        );
        for _ in 0..pruned.units {
            crate::phase_telemetry::add(
                "managed_cache_prune_staged_unit",
                std::time::Duration::ZERO,
            );
        }
        if pruned.deadline_stopped {
            crate::phase_telemetry::add(
                "managed_cache_prune_deadline_stop",
                std::time::Duration::ZERO,
            );
        }
        if pruned.units > 0 {
            progress.report(&format!(
                "gate {gate_name} pruned {} superseded build units ({} bytes) from managed cache {}",
                pruned.units, pruned.bytes, policy.key
            ));
            append_pruned_units(&directory, &pruned.staged);
        }
        if staging.exists()
            && let Some(host_state) = deferred_to
        {
            // The worker reads the size from here for `broker status`, and
            // is started now so the space comes back within its pass.
            crate::warn_unrecorded(
                "record the staged prune's size",
                std::fs::write(
                    root.join(format!(
                        "{}{}",
                        staging
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                        crate::storage_ledger::check::STAGED_BYTES_SUFFIX
                    )),
                    pruned.bytes.to_string(),
                ),
            );
            crate::storage_ledger::check::request_staged_deletion(host_state);
        }
        if staging.exists() && !deferred_deletion {
            let _span = crate::phase_telemetry::span("managed_cache_prune_inline_delete");
            crate::warn_unrecorded(
                "delete the pruned units",
                crate::storage_ledger::evict::delete_tree(&staging, &mut || {}, None).map(drop),
            );
        }
    }
    let rotated_before_run = bytes_after_prune > policy.max_bytes;
    if rotated_before_run {
        progress.report(&format!(
            "gate {gate_name} rotating managed cache {} ({} bytes exceeds {} bytes)",
            policy.key, bytes_after_prune, policy.max_bytes
        ));
        let retired = repository_root.join(format!(
            ".{}.retired-{}-{}",
            policy.key,
            epoch_ms(),
            std::process::id()
        ));
        std::fs::rename(&directory, &retired)?;
        std::fs::create_dir_all(&directory)?;
        std::fs::remove_dir_all(retired)?;
    } else {
        std::fs::create_dir_all(&directory)?;
    }
    Ok(Some(ManagedGateCacheRuntime {
        directory,
        provenance: ManagedGateCacheProvenance {
            key: policy.key.clone(),
            max_bytes: policy.max_bytes,
            bytes_before,
            bytes_after: None,
            inodes_before: usage_before.inodes,
            inodes_after: None,
            rotated_before_run,
            sources_refreshed: 0,
        },
    }))
}

pub(super) fn directory_usage(
    path: &Path,
) -> Result<crate::disk_headroom::DirectoryUsage, std::io::Error> {
    crate::disk_headroom::directory_usage_without_following_links(path)
}

pub(super) fn sha256_text(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
