//! Writing a tombstone note and reading its restore command.

use super::*;

/// The recovery archive a tombstone's note names, if any (its `archive:`
/// line).
pub(crate) fn note_archive(note: &str) -> Option<PathBuf> {
    note.lines()
        .find_map(|line| line.strip_prefix("archive: "))
        .map(|archive| PathBuf::from(archive.trim()))
}

/// The command that brings a retired checkout back at `path`.
pub(crate) fn restore_command(path: &Path) -> String {
    format!(
        "aethyme broker start --reuse '{}'",
        path.display().to_string().replace('\'', "'\\''")
    )
}

/// Write a tombstone holding `note` at `worktree`, where nothing is.
pub(crate) fn write_tombstone_note(worktree: &Path, note: &str) -> std::io::Result<()> {
    std::fs::create_dir(worktree)?;
    let file = worktree.join(TOMBSTONE_FILE);
    let written = std::fs::write(&file, note);
    if written.is_err() {
        if std::fs::symlink_metadata(&file).is_ok() {
            crate::warn_unrecorded(
                "remove a half-written tombstone file",
                std::fs::remove_file(&file),
            );
        }
        crate::warn_unrecorded(
            "remove a half-made tombstone",
            std::fs::remove_dir(worktree),
        );
    }
    written
}
