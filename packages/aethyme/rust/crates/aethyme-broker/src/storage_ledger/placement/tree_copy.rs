//! Copying a tree and checking that the source did not change.

use super::*;

/// The repository an archive's manifest names, if the manifest reads.
pub(super) fn manifest_repository(archive: &Path) -> Option<PathBuf> {
    let manifest = archive.join("manifest.json");
    let small = fs::metadata(&manifest).is_ok_and(|metadata| metadata.len() <= 32 * 1024 * 1024);
    let value: serde_json::Value = small
        .then(|| fs::read(&manifest).ok())
        .flatten()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())?;
    value
        .get("repository")
        .and_then(serde_json::Value::as_str)
        .map(PathBuf::from)
}

/// What [`copy_tree`] copied: the bytes and files, the entries as read from
/// the source (to compare the copy with), and the source's listing (to
/// prove it unchanged).
#[derive(Debug)]
pub(super) struct Copied {
    pub(super) bytes: u64,
    pub(super) files: u64,
    pub(super) entries: BTreeMap<PathBuf, Entry>,
    pub(super) source: Listing,
}

/// Copy `source` to the new directory `destination`, never following a
/// link: directories and links first, then the files by [`COPY_THREADS`]
/// threads (each hashed as read and submitted once written), then every
/// directory submitted deepest first. `Ok(None)` when `deadline` passed
/// first. Nothing here waits for the device's cache: [`flush_device`] does,
/// once, after the copy is in place.
pub(super) fn copy_tree(
    source: &Path,
    destination: &Path,
    deadline: Instant,
) -> io::Result<Option<Copied>> {
    let Some(listing) = list_tree(source, deadline)? else {
        return Ok(None);
    };
    if listing
        .directories
        .first()
        .is_none_or(|(relative, _)| !relative.as_os_str().is_empty())
    {
        return Err(io::Error::other(format!(
            "{} is not a directory",
            source.display()
        )));
    }
    for (relative, _) in &listing.directories {
        fs::create_dir(destination.join(relative))?;
    }
    for (relative, target) in &listing.links {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, destination.join(relative))?;
        #[cfg(not(unix))]
        {
            let _ = (relative, target);
            return Err(io::Error::other("links are not copied on this platform"));
        }
    }
    let copy = |file: &Listed, buffer: &mut [u8]| {
        copy_file(
            &source.join(&file.relative),
            &destination.join(&file.relative),
            buffer,
        )
    };
    let Some(digests) = for_each_file(&listing.files, deadline, &copy)? else {
        return Ok(None);
    };
    // Deepest first, so each directory's entries are submitted before it;
    // its mode last, so a read-only directory was still writable while filled.
    for (relative, permissions) in listing.directories.iter().rev() {
        let directory = destination.join(relative);
        fs::set_permissions(&directory, permissions.clone())?;
        submit(&fs::File::open(&directory)?)?;
    }
    Ok(Some(Copied {
        bytes: digests.iter().map(|(bytes, _)| bytes).sum(),
        files: digests.len() as u64,
        entries: listing.entries(digests),
        source: listing,
    }))
}

/// A file changed this close to (or after) the start of its listing may
/// change again within the same file system timestamp tick, unseen by its
/// stamp: it is read again instead (as Git treats a "racily clean" file).
const RACY_WINDOW_NS: i128 = 2_000_000_000;

/// Whether `source` is still what `copied` read: it lists as it did (same
/// entries, every file with the same size, inode, modification and
/// status-change time), and every file changed within [`RACY_WINDOW_NS`] of
/// the listing still has the digest that was copied. The copy, made from
/// one read of each file, is then a copy of the archive as it is.
/// `Ok(None)` when `deadline` passed first.
pub(super) fn source_unchanged(
    source: &Path,
    copied: &Copied,
    deadline: Instant,
) -> io::Result<Option<bool>> {
    let Some(now) = list_tree(source, deadline)? else {
        return Ok(None);
    };
    if now.shape() != copied.source.shape() {
        return Ok(Some(false));
    }
    let racy_from = copied.source.listed_at_ns - RACY_WINDOW_NS;
    let racy: Vec<Listed> = copied
        .source
        .files
        .iter()
        .filter(|file| file.stamp.modified_ns.max(file.stamp.changed_ns) >= racy_from)
        .cloned()
        .collect();
    let hash = |file: &Listed, buffer: &mut [u8]| hash_file(&source.join(&file.relative), buffer);
    let Some(digests) = for_each_file(&racy, deadline, &hash)? else {
        return Ok(None);
    };
    Ok(Some(racy.iter().zip(digests).all(
        |(file, (bytes, sha256))| {
            copied.entries.get(&file.relative) == Some(&Entry::File { bytes, sha256 })
        },
    )))
}

/// Copy the keep and dismissal markers of `source` beside `destination`,
/// replacing any there (each written aside, synced, then renamed in).
pub(super) fn copy_markers(source: &Path, destination: &Path) -> io::Result<()> {
    for (from, to) in [
        (
            super::super::keep_marker(source),
            super::super::keep_marker(destination),
        ),
        (
            super::super::dismiss_marker(source),
            super::super::dismiss_marker(destination),
        ),
    ] {
        match fs::symlink_metadata(&from) {
            Ok(metadata) if metadata.file_type().is_file() => {
                let staged = to.with_file_name(format!(
                    "{MIGRATING_PREFIX}{}.partial",
                    to.file_name()
                        .map(|name| name.to_string_lossy())
                        .unwrap_or_default()
                ));
                fs::copy(&from, &staged)?;
                fs::File::open(&staged)?.sync_all()?;
                fs::rename(&staged, &to)?;
            }
            Ok(_) => return Err(io::Error::other("a marker is not a plain file")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
