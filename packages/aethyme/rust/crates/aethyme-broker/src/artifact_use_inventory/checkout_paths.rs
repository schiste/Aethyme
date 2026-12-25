//! Every spelling of a checkout path, and its key.

use super::*;

/// The paths a checkout may have been keyed under: producers key the
/// canonical path, a session may record another spelling of it (a symlink,
/// say), and a path whose target no longer exists cannot be canonicalized, so
/// its symlink is followed by hand and its parent canonicalized instead.
pub(crate) fn checkout_path_variants(path: &Path) -> Vec<PathBuf> {
    let mut variants = vec![path.to_path_buf()];
    if let Ok(canonical) = path.canonicalize() {
        variants.push(canonical);
    } else {
        let target = follow_missing_symlinks(path);
        for candidate in [Some(target.as_path()), path.parent().map(|_| path)]
            .into_iter()
            .flatten()
        {
            if let (Some(parent), Some(name)) = (candidate.parent(), candidate.file_name())
                && let Ok(parent) = parent.canonicalize()
            {
                variants.push(parent.join(name));
            }
        }
    }
    variants.dedup();
    let mut seen = Vec::new();
    variants.retain(|variant| {
        let new = !seen.contains(variant);
        if new {
            seen.push(variant.clone());
        }
        new
    });
    variants
}

/// Follow a chain of symbolic links whose final target is missing, as far as
/// the links go (bounded). A path that is not a link comes back unchanged.
fn follow_missing_symlinks(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    for _ in 0..40 {
        let Ok(metadata) = fs::symlink_metadata(&current) else {
            break;
        };
        if !metadata.file_type().is_symlink() {
            break;
        }
        let Ok(link) = fs::read_link(&current) else {
            break;
        };
        current = if link.is_absolute() {
            link
        } else {
            current
                .parent()
                .map_or(link.clone(), |parent| parent.join(&link))
        };
    }
    current
}

/// The runtime-directory key of a checkout path, as producers compute it.
pub(crate) fn key_for_checkout_path(path: &Path) -> String {
    checkout_key(path).unwrap_or_default()
}
