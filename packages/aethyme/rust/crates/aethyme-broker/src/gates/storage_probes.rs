//! Storage probes of gates.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GateStorageProbe {
    pub(super) label: &'static str,
    pub(super) path: PathBuf,
}

pub(super) fn gate_storage_probes(
    main_root: &Path,
    database_path: &Path,
    checkout: &GitRepo,
    gate: &Gate,
    storage: GateStorageLocations,
) -> Vec<GateStorageProbe> {
    let mut probes = vec![
        GateStorageProbe {
            label: "repository state and gate output",
            path: main_root.join(".aethyme"),
        },
        GateStorageProbe {
            label: "broker database",
            path: database_path.parent().unwrap_or(main_root).to_path_buf(),
        },
        GateStorageProbe {
            label: "gate checkout",
            path: checkout.root().to_path_buf(),
        },
    ];
    if let (Some(cache_key), Some(cache_root)) =
        (gate.managed_cache.as_ref(), storage.gate_cache_dir())
    {
        let repository = git_origin_fingerprint(checkout);
        probes.push(GateStorageProbe {
            label: "managed gate cache",
            path: cache_root
                .join("gates")
                .join(repository)
                .join(&cache_key.key),
        });
    }
    if (!gate.resources.is_empty() || gate.managed_cache.is_some())
        && let Ok(database) = storage.resource_db_path()
    {
        probes.push(GateStorageProbe {
            label: "host resource database",
            path: database.parent().unwrap_or(main_root).to_path_buf(),
        });
    }
    probes
}

pub(super) fn gate_storage_refusal(
    main_root: &Path,
    probes: &[GateStorageProbe],
) -> Option<String> {
    gate_storage_refusal_with(
        probes,
        crate::verification::removable_volume_unavailable_reason,
        |path| {
            use std::os::unix::fs::MetadataExt;
            path.ancestors()
                .find_map(|ancestor| std::fs::metadata(ancestor).ok())
                .map(|metadata| metadata.dev())
        },
        |path| crate::disk_headroom::available_headroom_at_or_above_for(main_root, path),
    )
}
