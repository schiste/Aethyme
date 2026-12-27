//! Finding the checkout keys under the runtime directory.

use super::*;

/// The runtime directory when it exists as a real directory directly under
/// the repository's `.aethyme/run`; `None` when there is none yet.
pub(super) fn existing_runtime_directory(primary_root: &Path) -> io::Result<Option<PathBuf>> {
    let primary_root = primary_root.canonicalize()?;
    let runtime_dir = primary_root
        .join(".aethyme")
        .join("run")
        .join("artifact-use");
    match fs::symlink_metadata(&runtime_dir) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => {
            return Err(invalid_marker(
                "artifact-use runtime path is not a real directory",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    if runtime_dir.canonicalize()? != runtime_dir {
        return Err(invalid_marker(
            "artifact-use runtime directory path changed or contains a symlink",
        ));
    }
    Ok(Some(runtime_dir))
}

pub(super) fn list_keys(
    runtime_dir: &Path,
    report: &mut InventoryReport,
) -> io::Result<Vec<(String, KeyParts)>> {
    let _span = crate::phase_telemetry::span("artifact_use_reconcile_list");
    let mut keys: BTreeMap<String, KeyParts> = BTreeMap::new();
    for (count, entry) in fs::read_dir(runtime_dir)?.enumerate() {
        if count >= MAX_RUNTIME_ENTRIES {
            report.capped = true;
            break;
        }
        let name = entry?.file_name();
        let Some(name) = name.to_str() else {
            report.foreign_entries += 1;
            continue;
        };
        let (key, part) = if let Some(key) = name.strip_suffix(".init.lock") {
            (key, 1)
        } else if let Some(key) = name.strip_suffix(".lock") {
            (key, 0)
        } else if let Some(key) = name.strip_suffix(".markers") {
            (key, 2)
        } else {
            report.foreign_entries += 1;
            continue;
        };
        if key.len() != KEY_HEX_LEN || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            report.foreign_entries += 1;
            continue;
        }
        let parts = keys.entry(key.to_owned()).or_default();
        match part {
            0 => parts.lock = true,
            1 => parts.init = true,
            _ => parts.markers = true,
        }
    }
    Ok(keys.into_iter().collect())
}

/// The primary root a runtime directory (`<root>/.aethyme/run/artifact-use`)
/// belongs to.
pub(super) fn primary_root_of(runtime_dir: &Path) -> io::Result<PathBuf> {
    runtime_dir
        .ancestors()
        .nth(3)
        .map(Path::to_path_buf)
        .ok_or_else(|| invalid_marker("artifact-use runtime directory has no repository root"))
}
