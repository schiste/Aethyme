//! Whether the index stat data can be trusted, and what to add.

use super::*;

/// Copy the checkout's index to `copy` for `add -u` to refresh, keeping its
/// stat data valid. The copy takes the original's modification time: Git
/// judges an entry racily clean (and re-reads it) when its mtime is not older
/// than the index file's, and a copy stamped "now" would make an edit made in
/// the second the original was written pass for unchanged. When the time
/// cannot be kept, or the file system does not keep a real inode change time
/// (`filesystem_keeps_ctime_and_inode`; counted as
/// `checkout_snapshot_index_copy_fs_untrusted` and
/// `checkout_snapshot_index_copy_stat_lost`), the plain copy is stamped one
/// second after the epoch instead: every entry is then racily clean and is
/// re-read. The plain copy keeps every entry (intent-to-add and unmerged ones
/// included), which a tree read back into a fresh index would lose. A zero
/// timestamp would mean "never racy", hence not zero.
pub(super) fn copy_index_for_refresh(
    ctx: &Ctx<'_>,
    real: &Path,
    copy: &Path,
) -> Result<(), SnapshotError> {
    if !index_stat_data_trusted(ctx.folder) {
        crate::phase_telemetry::add("checkout_snapshot_index_copy_fs_untrusted", Duration::ZERO);
    } else if crate::git::copy_index_with_its_timestamp(real, copy).is_ok() {
        return Ok(());
    } else {
        crate::phase_telemetry::add("checkout_snapshot_index_copy_stat_lost", Duration::ZERO);
    }
    std::fs::copy(real, copy)?;
    stamp_racy(copy, |path| std::fs::metadata(path)?.modified())
}

/// Stamp `copy` one second after the epoch and read it back through
/// `modified_of`: a stamp that reads back later would let Git trust entries it
/// must re-read, so it fails closed, as `copy_index_with_its_timestamp` does.
pub(super) fn stamp_racy(
    copy: &Path,
    modified_of: impl Fn(&Path) -> std::io::Result<std::time::SystemTime>,
) -> Result<(), SnapshotError> {
    let stamp = std::time::UNIX_EPOCH + Duration::from_secs(1);
    std::fs::File::options()
        .write(true)
        .open(copy)?
        .set_modified(stamp)?;
    if modified_of(copy)? > stamp {
        return Err(SnapshotError::Io(
            "the index copy's racy timestamp was not kept".to_string(),
        ));
    }
    Ok(())
}

fn index_stat_data_trusted(folder: &Path) -> bool {
    #[cfg(test)]
    if FORCE_UNTRUSTED_STAT.with(std::cell::Cell::get) {
        return false;
    }
    crate::git::filesystem_keeps_ctime_and_inode(folder)
}

pub(super) fn add_pathspecs(
    ctx: &Ctx<'_>,
    index: &Path,
    pathspec_file: &Path,
) -> Result<(), SnapshotError> {
    let argument = format!("--pathspec-from-file={}", pathspec_file.display());
    ctx.bytes(
        &[
            "--literal-pathspecs",
            "add",
            "-A",
            &argument,
            "--pathspec-file-nul",
        ],
        Some(index),
        None,
        true,
    )?;
    Ok(())
}
