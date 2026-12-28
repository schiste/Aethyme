//! Git directories and the local configuration that affects them.

use super::*;

pub(super) fn canonical_git_directory(manifest_dir: &Path, args: &[&str]) -> Option<PathBuf> {
    let reported = PathBuf::from(git_output(manifest_dir, args)?);
    let absolute = if reported.is_absolute() {
        reported
    } else {
        manifest_dir.join(reported)
    };
    let canonical = fs::canonicalize(absolute).ok()?;
    let metadata = fs::symlink_metadata(&canonical).ok()?;
    metadata.file_type().is_dir().then_some(canonical)
}

fn parse_config_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "" | "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

pub(super) fn local_git_config_state(manifest_dir: &Path) -> Option<(bool, bool)> {
    // Disable include expansion so include/includeIf declarations themselves
    // remain visible. A local include can add an arbitrary config source or a
    // missing include can appear later; in either case use the conservative
    // always-recheck path instead of claiming a bounded config watch.
    let bytes = git_stdout_bounded(
        manifest_dir,
        &[
            "config",
            "--null",
            "--no-includes",
            "--show-origin",
            "--list",
        ],
        MAX_CONFIG_LIST_BYTES,
    )?;
    if !bytes.is_empty() && bytes.last() != Some(&0) {
        return None;
    }
    let fields = bytes
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .collect::<Vec<_>>();
    if fields.len() % 2 != 0 {
        return None;
    }

    let mut worktree_config = false;
    let mut sparse_checkout = false;
    for pair in fields.as_chunks::<2>().0 {
        let origin = std::str::from_utf8(pair[0]).ok()?;
        if !origin.starts_with("file:") {
            return None;
        }
        let setting = std::str::from_utf8(pair[1]).ok()?;
        let (key, value) = setting.split_once('\n')?;
        let key = key.to_ascii_lowercase();
        if key.starts_with("filter.") {
            // A configured clean filter can execute arbitrary external code
            // while Git computes the dirty bit. Its full dependency surface
            // is not a bounded build input, so use the conservative fallback.
            return None;
        }
        if key == "include.path" || (key.starts_with("includeif.") && key.ends_with(".path")) {
            return None;
        }
        if key == "extensions.worktreeconfig" {
            worktree_config = parse_config_bool(value)?;
        } else if key == "core.sparsecheckout" {
            sparse_checkout = parse_config_bool(value)?;
        }
    }
    Some((worktree_config, sparse_checkout))
}
