//! Editions inherited from a Cargo workspace.

use super::{manifest_if_present, read_manifest, supported_rust_edition};
use std::path::{Path, PathBuf};
use toml::Value;

pub(super) fn inherited_workspace_edition(
    package_manifest_path: &Path,
    package_manifest: &Value,
    package: &toml::map::Map<String, Value>,
) -> Option<String> {
    let workspace_manifest_path = match package.get("workspace") {
        Some(Value::String(path)) if package_manifest.get("workspace").is_none() => {
            let workspace_root = Path::new(path);
            let workspace_root = if workspace_root.is_absolute() {
                workspace_root.to_path_buf()
            } else {
                package_manifest_path.parent()?.join(workspace_root)
            };
            workspace_root.join("Cargo.toml")
        }
        Some(_) => return None,
        None => nearest_workspace_manifest(package_manifest_path, package_manifest)?,
    };
    let workspace_manifest = if workspace_manifest_path == package_manifest_path {
        package_manifest.clone()
    } else {
        read_manifest(&workspace_manifest_path)?
    };
    let workspace = workspace_manifest.get("workspace")?.as_table()?;
    let workspace_package = workspace.get("package")?.as_table()?;
    let edition = workspace_package.get("edition")?.as_str()?;
    supported_rust_edition(edition).then(|| edition.to_owned())
}

pub(super) fn nearest_workspace_manifest(
    package_manifest_path: &Path,
    package_manifest: &Value,
) -> Option<PathBuf> {
    let mut directory = package_manifest_path.parent()?.to_path_buf();
    loop {
        let manifest_path = directory.join("Cargo.toml");
        if let Some(manifest) = manifest_if_present(&manifest_path)? {
            let manifest = if manifest_path == package_manifest_path {
                package_manifest.clone()
            } else {
                manifest
            };
            if manifest
                .get("workspace")
                .and_then(Value::as_table)
                .is_some()
            {
                return Some(manifest_path);
            }
        }

        let parent = directory.parent()?;
        if parent == directory {
            return None;
        }
        directory = parent.to_path_buf();
    }
}
