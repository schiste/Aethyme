//! Copying the index without losing what makes it fresh.

use super::*;

/// Copy `index` to `destination` and give the copy the original's
/// modification time, so Git's racy-clean rule judges the copy's entries
/// against the moment the original was written. A copy taken while the
/// index was being rewritten is refused.
pub(crate) fn copy_index_with_its_timestamp(
    index: &Path,
    destination: &Path,
) -> Result<(), SeedFallback> {
    let before = std::fs::metadata(index).map_err(|_| SeedFallback::Unreadable)?;
    let modified = before.modified().map_err(|_| SeedFallback::Unreadable)?;
    let bytes = std::fs::read(index).map_err(|_| SeedFallback::Unreadable)?;
    let after = std::fs::metadata(index).map_err(|_| SeedFallback::Unreadable)?;
    if bytes.len() as u64 != before.len()
        || after.len() != before.len()
        || after.modified().ok() != Some(modified)
    {
        return Err(SeedFallback::IndexMoving);
    }
    std::fs::write(destination, &bytes).map_err(|_| SeedFallback::Unreadable)?;
    std::fs::File::options()
        .write(true)
        .open(destination)
        .and_then(|file| file.set_modified(modified))
        .map_err(|_| SeedFallback::TimestampNotKept)?;
    // The racy-clean rule judges entries against this timestamp: a copy that
    // reads back later than the original would trust entries Git must re-read.
    let kept = std::fs::metadata(destination)
        .and_then(|metadata| metadata.modified())
        .map_err(|_| SeedFallback::TimestampNotKept)?;
    if kept > modified {
        return Err(SeedFallback::TimestampNotKept);
    }
    Ok(())
}

/// Whether the file system holding `path` keeps a real inode change time and
/// inode number, which the seeded hash relies on to notice a same-size edit
/// whose modification time was put back. Only file systems known to do so
/// say yes: APFS and HFS+ on macOS; ext2/3/4, xfs, btrfs, zfs and tmpfs on
/// Linux. exFAT, FAT, SMB, NFS, FUSE and anything unknown, and any error,
/// say no. One `statfs` call, cheap enough not to cache.
pub(crate) fn filesystem_keeps_ctime_and_inode(path: &Path) -> bool {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        let mut stat = std::mem::MaybeUninit::<libc::statfs>::zeroed();
        // SAFETY: `c_path` is NUL terminated and `stat` is writable storage of
        // the type statfs fills; it is read only after a successful call.
        if unsafe { libc::statfs(c_path.as_ptr(), stat.as_mut_ptr()) } != 0 {
            return false;
        }
        // SAFETY: the successful call initialized the structure.
        let stat = unsafe { stat.assume_init() };
        #[cfg(target_os = "macos")]
        {
            let name: Vec<u8> = stat
                .f_fstypename
                .iter()
                .take_while(|byte| **byte != 0)
                .map(|byte| *byte as u8)
                .collect();
            matches!(name.as_slice(), b"apfs" | b"hfs")
        }
        #[cfg(target_os = "linux")]
        {
            const KNOWN: [i64; 5] = [
                0xEF53,      // ext2, ext3, ext4
                0x5846_5342, // xfs
                0x9123_683E, // btrfs
                0x2FC1_2FC1, // zfs
                0x0102_1994, // tmpfs
            ];
            // `f_type` is i64 on glibc x86_64 but a narrower or unsigned type on
            // other Linux targets, so the cast stays.
            #[allow(clippy::unnecessary_cast)]
            let kind = stat.f_type as i64;
            KNOWN.contains(&kind)
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        std::mem::drop(path);
        false
    }
}
