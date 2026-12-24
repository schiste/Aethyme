//! The Rust edition rustfmt must be told.

use super::inherited_workspace_edition;
use std::fs;
use std::path::Path;
use toml::Value;

/// Editions Cargo currently accepts. Refuse unknown values so rustfmt
/// cannot silently use its default edition when the manifest is malformed
/// or ahead of the installed toolchain.
pub(super) fn supported_rust_edition(edition: &str) -> bool {
    matches!(edition, "2015" | "2018" | "2021" | "2024")
}

/// Return `None` for manifest access or parse errors, `Some(None)` when the
/// manifest does not exist, and `Some(Some(_))` for a parsed manifest.
pub(super) fn manifest_if_present(path: &Path) -> Option<Option<Value>> {
    match fs::symlink_metadata(path) {
        Ok(_) => read_manifest(path).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(None),
        Err(_) => None,
    }
}

pub(super) fn read_manifest(path: &Path) -> Option<Value> {
    fs::read_to_string(path).ok()?.parse::<Value>().ok()
}

/// Resolve the edition for a Rust source file. A source tree without any
/// Cargo manifest keeps rustfmt's historical 2015 default. If a manifest is
/// present but malformed, has no owning package, or declares unresolved
/// inheritance, decline the proposal instead of formatting with the wrong
/// edition.
pub(super) fn rust_edition(
    repo_path: &Path,
    repo_path_prefix: &Path,
    file_path: &Path,
) -> Option<String> {
    let repo_root = fs::canonicalize(repo_path).ok()?;
    let candidate = if file_path.is_absolute() {
        file_path.to_path_buf()
    } else {
        let relative_path = file_path
            .strip_prefix(repo_path_prefix)
            .unwrap_or(file_path);
        repo_root.join(relative_path)
    };
    let file_path = fs::canonicalize(candidate).ok()?;
    if !file_path.starts_with(&repo_root) {
        return None;
    }

    let mut directory = file_path.parent()?.to_path_buf();
    loop {
        let manifest_path = directory.join("Cargo.toml");
        if let Some(manifest) = manifest_if_present(&manifest_path)? {
            let canonical_manifest = fs::canonicalize(&manifest_path).ok()?;
            if !canonical_manifest.starts_with(&repo_root) {
                return None;
            }
            let package = manifest.get("package")?.as_table()?;
            return match package.get("edition") {
                None => Some("2015".to_owned()),
                Some(Value::String(edition)) if supported_rust_edition(edition) => {
                    Some(edition.clone())
                }
                Some(Value::Table(inheritance))
                    if inheritance.len() == 1
                        && inheritance.get("workspace").and_then(Value::as_bool) == Some(true) =>
                {
                    inherited_workspace_edition(&manifest_path, &manifest, package)
                }
                _ => None,
            };
        }

        if directory == repo_root {
            break;
        }
        let parent = directory.parent()?;
        if !parent.starts_with(&repo_root) {
            break;
        }
        directory = parent.to_path_buf();
    }

    Some("2015".to_owned())
}
