//! Directory items of an inventory.

use super::*;

pub(super) fn directory_item_path(relative_path: &Path) -> Option<String> {
    let mut value = relative_path.to_str()?.to_owned();
    if !value.ends_with('/') {
        value.push('/');
    }
    Some(value)
}

fn directory_item_digest(relative_path: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"aethyme-local-sensitive-view-directory-v1\0");
    hash.update(relative_path.as_bytes());
    format!("sha256:{:x}", hash.finalize())
}

/// Inventory every entry under the analysis-view root. Directories are stored
/// in the existing immutable item table with trailing-slash paths and a
/// path/type digest; regular file bytes retain their ordinary SHA-256. This is
/// intentionally limited to views, where restart-safe pin deletion requires
/// an exact original directory layout.
pub(super) fn collect_view_tree(
    store: &CollaborationStore,
    relative: &Path,
    files: &mut Vec<FileItem>,
    unknown: &mut Vec<String>,
) -> Result<(), SensitiveError> {
    let path = store.project_dir().join(relative);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() {
        unknown.push(relative.to_string_lossy().into_owned());
        return Ok(());
    }
    if metadata.is_dir() {
        let Some(relative_path) = directory_item_path(relative) else {
            unknown.push(relative.to_string_lossy().into_owned());
            return Ok(());
        };
        files.push(FileItem {
            sha256: directory_item_digest(&relative_path),
            relative_path,
            bytes: 0,
        });
        let mut entries = fs::read_dir(&path)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            collect_view_tree(store, &relative.join(entry.file_name()), files, unknown)?;
        }
        return Ok(());
    }
    if metadata.is_file() {
        let Some(relative_path) = relative.to_str().map(str::to_owned) else {
            unknown.push(relative.to_string_lossy().into_owned());
            return Ok(());
        };
        let (sha256, bytes) = if relative.file_name().and_then(|name| name.to_str())
            == Some("CURRENT")
        {
            let bytes = read_bounded_regular_file(&path, 25).map_err(|_| {
                SensitiveError::Invalid("analysis-view CURRENT is unreadable or oversized".into())
            })?;
            (
                format!("sha256:{:x}", Sha256::digest(&bytes)),
                bytes.len() as u64,
            )
        } else {
            hash_file(&path)?
        };
        files.push(FileItem {
            relative_path,
            sha256,
            bytes,
        });
    } else {
        unknown.push(relative.to_string_lossy().into_owned());
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub(super) struct DatabaseItem {
    pub(super) table_name: String,
    pub(super) row_count: u64,
    pub(super) bytes: u64,
    pub(super) sha256: String,
}

#[derive(Debug, Clone)]
pub(super) struct ExportItem {
    pub(super) path: String,
    pub(super) kind: String,
    pub(super) sha256: String,
    pub(super) bytes: u64,
    pub(super) state: String,
}

pub(super) fn quote_identifier(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}
