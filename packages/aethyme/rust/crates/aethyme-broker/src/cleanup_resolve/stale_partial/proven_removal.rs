//! Removing a partial proven to be held.

use super::*;

/// Remove exactly the proven files, then the directories they leave empty.
/// The record goes last, so a removal that stops can be proven and resumed; a
/// file nobody proved makes a directory removal fail and stays.
pub(in super::super) fn remove_proven_partial(
    partial: &Path,
    tree: &StagingTree,
    deadline: Option<Instant>,
) -> Result<(), Unproven> {
    let gained = || Unproven::Fact("it gained a file while it was removed".into());
    let remove_directory = |path: &Path| {
        std::fs::remove_dir(path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::DirectoryNotEmpty {
                gained()
            } else {
                operational("cannot remove a proven directory".into())(error)
            }
        })
    };
    let record = Path::new(RETIREMENT_ARCHIVE_RECORD_FILE);
    for relative in tree.files.iter().filter(|path| path.as_path() != record) {
        check_time(deadline)?;
        std::fs::remove_file(partial.join(relative))
            .map_err(operational("cannot remove a proven file".into()))?;
    }
    for directory in tree.directories.iter().rev() {
        check_time(deadline)?;
        remove_directory(&partial.join(directory))?;
    }
    let left = std::fs::read_dir(partial)
        .map_err(operational("cannot read the emptied staging".into()))?
        .take(2)
        .count();
    if left != 1 {
        return Err(gained());
    }
    // The record must not be lost before the removals it vouches for last.
    sync_archive_directory(partial)
        .map_err(operational("cannot sync the emptied staging".into()))?;
    std::fs::remove_file(partial.join(record))
        .map_err(operational("cannot remove the staging record".into()))?;
    remove_directory(partial)
}
