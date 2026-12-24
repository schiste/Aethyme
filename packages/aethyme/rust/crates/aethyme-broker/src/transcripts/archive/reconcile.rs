//! Reconciling a restore with what is already there.

use super::*;

/// SHA-256 of the first `len` bytes of `name`, or `None` when it is shorter
/// or unreadable.
pub(super) fn prefix_digest(directory: &Dir, name: &CString, len: u64) -> Option<String> {
    let (file, _) = directory.open_read(name).ok()?;
    let mut unpaced = Pacer::new(None);
    let (read, digest) = digest_reader(file.take(len), &mut unpaced).ok()?;
    (read == len).then_some(digest)
}

/// Settle the fragment's backup link after a merge attempt. Returns the
/// backup's name when it had to be kept.
///
/// Unpublished: the original path still holds the fragment, so the backup
/// (the same file) is simply removed. Published: the backup is the old
/// fragment file; bytes a writer appended to it after the merge read it are
/// appended to the published file, and the backup is removed only once it
/// is exactly what was carried over. Anything else keeps it.
pub(crate) fn reconcile_backup(
    directory: &Dir,
    original_name: &CString,
    backup: &CString,
    before: Stamp,
    published: bool,
) -> Option<CString> {
    let Ok(now) = directory.stamp(backup) else {
        return Some(backup.clone());
    };
    if !published {
        let same_file = directory
            .stamp(original_name)
            .is_ok_and(|original| original.inode == now.inode && original.device == now.device);
        if same_file {
            super::super::best_effort(directory.unlink(backup));
            super::super::best_effort(directory.sync());
            return None;
        }
        return Some(backup.clone());
    }
    if now == before {
        super::super::best_effort(directory.unlink(backup));
        super::super::best_effort(directory.sync());
        return None;
    }
    let grew = now.inode == before.inode && now.device == before.device && now.len > before.len;
    if !grew {
        return Some(backup.clone());
    }
    let appended = append_growth(directory, original_name, backup, before, now);
    if appended.is_ok() && directory.stamp(backup).ok() == Some(now) {
        super::super::best_effort(directory.unlink(backup));
        super::super::best_effort(directory.sync());
        return None;
    }
    Some(backup.clone())
}

/// Append to the published file what a writer added to the old fragment
/// (now the backup) after the merge read it.
fn append_growth(
    directory: &Dir,
    original_name: &CString,
    backup: &CString,
    before: Stamp,
    now: Stamp,
) -> io::Result<()> {
    let (mut source, opened) = directory.open_read(backup)?;
    if opened != now {
        return Err(io::Error::other("the fragment changed again"));
    }
    std::io::Seek::seek(&mut source, std::io::SeekFrom::Start(before.len))?;
    let target = directory.open_append(original_name)?;
    let mut writer = BufWriter::with_capacity(CHUNK, &target);
    std::io::copy(&mut source.take(now.len - before.len), &mut writer)?;
    writer.flush()?;
    drop(writer);
    safe_fs::full_sync(target.as_raw_fd())
}
