//! Publishing synced bytes without replacing a file.

use super::*;

/// Publish synced bytes only if the target directory entry is absent.
/// A hard link is atomic and never replaces an entry that appears while the
/// temporary is being written. Existing files, directories and symlinks are
/// operator choices; return false without opening or changing them.
/// On Unix, sync the containing directory after temporary cleanup. Other
/// platforms retain no-replace publication without a directory durability claim.
pub(crate) fn write_synced_if_absent(target: &Path, bytes: &[u8]) -> io::Result<bool> {
    let published = with_synced_temporary(target, bytes, |temporary| {
        hard_link_if_absent(temporary, target)
    })?;
    sync_published_parent(target, published)?;
    Ok(published)
}

/// [`write_synced_if_absent`] through a temporary named as in
/// [`with_synced_temporary_named`].
pub(crate) fn write_synced_if_absent_named(
    target: &Path,
    prefix: &str,
    suffix: &str,
    bytes: &[u8],
) -> io::Result<bool> {
    let published = with_synced_temporary_named(target, prefix, suffix, bytes, |temporary| {
        hard_link_if_absent(temporary, target)
    })?;
    sync_published_parent(target, published)?;
    Ok(published)
}

fn hard_link_if_absent(temporary: &Path, target: &Path) -> io::Result<bool> {
    match fs::hard_link(temporary, target) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg_attr(not(unix), allow(unused_variables))]
fn sync_published_parent(target: &Path, published: bool) -> io::Result<()> {
    #[cfg(unix)]
    if published {
        fs::File::open(target.parent().expect("temporary creation checked parent"))?.sync_all()?;
    }
    Ok(())
}
