//! Normalizing claimed paths and refusing aliases of one another.

use super::*;

pub(super) fn normalized_path(path: &str) -> Result<String, Error> {
    crate::broker::normalize_lease_path(path)?;
    if path.ends_with('/') || path.contains(['\\', ':']) || path.chars().any(char::is_control) {
        return Err(invalid(
            "use one repository-relative file path without control characters, colons or backslashes",
        ));
    }
    // Conservatively collide case, Unicode normalization and trailing-dot/space
    // aliases even on filesystems where those names could be distinct.
    path.split('/')
        .map(|component| {
            let component: String = component
                .trim_end_matches(['.', ' '])
                .nfc()
                .flat_map(char::to_lowercase)
                .collect();
            if component.is_empty() || component == ".git" {
                return Err(invalid(
                    "empty or Git-administrative path components are not artifacts",
                ));
            }
            Ok(component)
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|components| components.join("/"))
}

pub(super) fn reject_aliases(root: &Path, path: &str) -> Result<(), Error> {
    let mut current = root.to_path_buf();
    for component in path.split('/') {
        current.push(component);
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(invalid(
                        "symlink aliases are unsupported; claim the actual repository path",
                    ));
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt as _;
                    if metadata.is_file() && metadata.nlink() != 1 {
                        return Err(invalid("hard-linked artifacts are unsupported"));
                    }
                }
                if current == root.join(path) && !metadata.is_file() {
                    return Err(invalid(
                        "the artifact must name a file, not a directory or device",
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}
