//! Collecting the state files of an operation in progress.

use super::*;

/// Operation-state files to store: `(path inside git-state/, file)`.
pub(super) fn collect_state_files(git_dir: &Path, unmerged: bool) -> Vec<(String, PathBuf)> {
    fn walk(base: &Path, relative: &str, depth: usize, out: &mut Vec<(String, PathBuf)>) {
        if out.len() >= STATE_FILES_MAX {
            return;
        }
        let path = base.join(relative);
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            return;
        };
        if metadata.is_file() {
            if metadata.len() <= STATE_FILE_MAX_BYTES {
                out.push((relative.to_string(), path));
            }
        } else if metadata.is_dir() && depth < STATE_DEPTH_MAX {
            let Ok(entries) = std::fs::read_dir(&path) else {
                return;
            };
            let mut names = entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().into_string().ok())
                .collect::<Vec<_>>();
            names.sort();
            for name in names {
                walk(base, &format!("{relative}/{name}"), depth + 1, out);
            }
        }
    }
    let mut files = Vec::new();
    for name in OPERATION_MARKERS
        .iter()
        .chain(EXTRA_STATE_FILES.iter())
        .copied()
        .chain(std::iter::once("logs/HEAD"))
    {
        walk(git_dir, name, 0, &mut files);
    }
    if unmerged {
        walk(git_dir, "index", 0, &mut files);
    }
    files
}

/// The `git-state/` tree of the envelope.
pub(super) fn state_tree(
    ctx: &Ctx<'_>,
    files: &[(String, PathBuf)],
) -> Result<String, SnapshotError> {
    if files.is_empty() {
        return ctx.empty_tree();
    }
    let mut paths = Vec::new();
    for (_, path) in files {
        let text = path.to_string_lossy();
        if text.contains('\n') {
            continue;
        }
        paths.extend_from_slice(text.as_bytes());
        paths.push(b'\n');
    }
    let oids = ctx.bytes(
        &["hash-object", "-w", "--no-filters", "--stdin-paths"],
        None,
        Some(&paths),
        false,
    )?;
    let oids = String::from_utf8_lossy(&oids);
    let mut index_info = String::new();
    let kept = files
        .iter()
        .filter(|(_, path)| !path.to_string_lossy().contains('\n'));
    for ((relative, _), oid) in kept.zip(oids.lines()) {
        index_info.push_str(&format!("100644 {oid}\tgit-state/{relative}\n"));
    }
    let index = ctx.private_index("snapshot-state");
    ctx.bytes(
        &["update-index", "--add", "--index-info"],
        Some(&index),
        Some(index_info.as_bytes()),
        false,
    )?;
    ctx.text(&["write-tree"], Some(&index))
}
