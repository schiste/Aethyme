//! The recursive walk that names every fragment.

use std::path::Path;

use crate::layout::{FRAGMENT_EXT, INDEX_SUBDIR, OVERLAYS_SUBDIR};

pub(super) fn collect_bin_files(
    root: &Path,
    current: &Path,
    out: &mut Vec<String>,
) -> std::io::Result<()> {
    let entries = std::fs::read_dir(current)?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // Skip the index subdir and the .gitattributes file at
        // graph root.
        if name == INDEX_SUBDIR || name == OVERLAYS_SUBDIR || name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_bin_files(root, &path, out)?;
        } else if let Some(rel_with_ext) = name.strip_suffix(&format!(".{FRAGMENT_EXT}")) {
            // Reconstruct repo-relative source path.
            let parent_rel = path
                .parent()
                .and_then(|p| p.strip_prefix(root).ok())
                .unwrap_or(Path::new(""));
            let mut source_path = String::new();
            for (i, comp) in parent_rel.components().enumerate() {
                if i > 0 {
                    source_path.push('/');
                }
                source_path.push_str(&comp.as_os_str().to_string_lossy());
            }
            if !source_path.is_empty() {
                source_path.push('/');
            }
            source_path.push_str(rel_with_ext);
            out.push(source_path);
        }
    }
    Ok(())
}
