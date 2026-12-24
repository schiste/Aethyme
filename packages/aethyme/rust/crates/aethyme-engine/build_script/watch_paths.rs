//! The paths whose change reruns this script.

use super::*;

fn source_identity_watch_paths(manifest_dir: &Path, commit: &str) -> Option<Vec<PathBuf>> {
    let repo_root = canonical_git_directory(manifest_dir, &["rev-parse", "--show-toplevel"])?;
    let git_dir = canonical_git_directory(manifest_dir, &["rev-parse", "--absolute-git-dir"])?;
    let common_dir = canonical_git_directory(
        manifest_dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;

    let (worktree_config_enabled, sparse_checkout) = local_git_config_state(manifest_dir)?;
    if sparse_checkout {
        return None;
    }

    // Cargo compares rerun-if-changed inputs by modification time. That is
    // insufficient for switching between linked worktrees whose `.git` pointer
    // files are older than the shared target's cached build output. The project
    // Cargo config supplies an exact root value that Cargo fingerprints as an
    // environment input; missing or mismatched config takes the conservative
    // always-recheck path in the caller.
    let configured_root = std::env::var_os(SOURCE_ROOT_ENV)?;
    let configured_root = fs::canonicalize(configured_root).ok()?;
    if configured_root != repo_root {
        return None;
    }

    let mut watches = BTreeSet::new();
    if git_dir != common_dir {
        add_file_watch(&git_dir.join("commondir"), false, &mut watches)?;
    }
    let head_path = git_dir.join("HEAD");
    add_file_watch(&head_path, false, &mut watches)?;
    add_file_watch(&git_dir.join("index"), false, &mut watches)?;
    add_file_watch(&common_dir.join("config"), false, &mut watches)?;
    let worktree_config = git_dir.join("config.worktree");
    let has_worktree_config = fs::symlink_metadata(&worktree_config).is_ok();
    if worktree_config_enabled || has_worktree_config {
        add_file_watch(&worktree_config, true, &mut watches)?;
    }

    let attributes = common_dir.join("info/attributes");
    match fs::symlink_metadata(&attributes) {
        Ok(metadata) if metadata.file_type().is_file() => {
            watches.insert(attributes);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let info = common_dir.join("info");
            let metadata = fs::symlink_metadata(&info).ok()?;
            if !metadata.file_type().is_dir() {
                return None;
            }
            watches.insert(info);
        }
        _ => return None,
    }

    add_current_ref_watch(manifest_dir, &git_dir, &common_dir, commit, &mut watches)?;
    add_tracked_files(&repo_root, &mut watches)?;

    let current_commit = git_output(
        manifest_dir,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
    )?;
    if current_commit != commit {
        return None;
    }

    let mut output_bytes = "cargo:rerun-if-changed=build.rs\n".len()
        + format!("cargo:rerun-if-env-changed={SOURCE_ROOT_ENV}\n").len();
    for path in &watches {
        let text = path.to_str()?;
        if text.bytes().any(|byte| byte < 0x20 || byte == 0x7f) {
            return None;
        }
        output_bytes = output_bytes.checked_add(
            "cargo:rerun-if-changed="
                .len()
                .checked_add(text.len())?
                .checked_add(1)?,
        )?;
        if output_bytes > MAX_WATCH_DIRECTIVE_BYTES {
            return None;
        }
    }
    Some(watches.into_iter().collect())
}

pub(super) fn emit_source_identity_reruns(
    manifest_dir: Option<&Path>,
    commit: &str,
    identity_uncertain: bool,
) {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed={SOURCE_ROOT_ENV}");
    if identity_uncertain {
        println!("cargo:rerun-if-changed={ALWAYS_RECHECK}");
        return;
    }
    match manifest_dir.and_then(|directory| source_identity_watch_paths(directory, commit)) {
        Some(paths) => {
            for path in paths {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
        None => println!("cargo:rerun-if-changed={ALWAYS_RECHECK}"),
    }
}
