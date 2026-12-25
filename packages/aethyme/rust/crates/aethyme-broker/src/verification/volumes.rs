//! Removable volumes and path containment.

use super::*;

pub(crate) fn removable_volume_unavailable_reason(path: &Path) -> Option<String> {
    let resolved = match crate::broker::lifecycle::canonical_prefix(path) {
        Ok(resolved) => resolved,
        Err(reason) => {
            return Some(format!(
                "cannot safely resolve {} before checking its volume: {reason}",
                path.display()
            ));
        }
    };
    removable_volume_unavailable_reason_with_root(&resolved, Path::new("/Volumes"))
}

pub(super) fn removable_volume_unavailable_reason_with_root(
    path: &Path,
    volumes: &Path,
) -> Option<String> {
    let relative = path.strip_prefix(volumes).ok()?;
    let name = relative.components().next()?;
    let mount = volumes.join(name);
    if !mount.is_dir() {
        return Some(format!("volume {} is not mounted", mount.display()));
    }
    use std::os::unix::fs::MetadataExt;
    let (Ok(mount_metadata), Ok(volumes_metadata)) =
        (std::fs::metadata(&mount), std::fs::metadata(volumes))
    else {
        return Some(format!("cannot verify mounted volume {}", mount.display()));
    };
    (mount_metadata.dev() == volumes_metadata.dev()).then(|| {
        format!(
            "{} is not a mounted volume (it is a directory on the startup disk)",
            mount.display()
        )
    })
}

/// Conservatively treat paths with ambiguous missing-suffix traversal as
/// inside the repository. Placement itself reports the resolution refusal.
#[cfg(test)]
pub(super) fn path_is_inside(root: &Path, candidate: &Path) -> bool {
    match (
        crate::broker::lifecycle::canonical_prefix(root),
        crate::broker::lifecycle::canonical_prefix(candidate),
    ) {
        (Ok(root), Ok(candidate)) => candidate.starts_with(root),
        _ => true,
    }
}
