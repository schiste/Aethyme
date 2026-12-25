//! Uncommitted edits found in the primary checkout.

use super::*;

/// The root of the enrolled primary checkout containing `path`, if any.
///
/// The nearest ancestor with a `.git` entry decides: a directory means a
/// primary checkout, a file means a linked worktree (or submodule), which is
/// not this module's concern.
pub(crate) fn primary_root(path: &Path) -> Option<PathBuf> {
    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        let git = ancestor.join(".git");
        match std::fs::symlink_metadata(&git) {
            Ok(meta) if meta.is_dir() => {
                return ancestor.join(".aethyme").is_dir().then(|| {
                    std::fs::canonicalize(ancestor).unwrap_or_else(|_| ancestor.to_path_buf())
                });
            }
            Ok(_) => return None,
            Err(_) => {}
        }
    }
    None
}

/// Write targets that sit in an enrolled primary checkout and are neither
/// Aethyme's own files nor gitignored scratch.
pub(crate) fn primary_edits(targets: &[PathBuf]) -> Vec<PrimaryEdit> {
    let mut found: Vec<PrimaryEdit> = Vec::new();
    let mut ignore_cache: Vec<(PathBuf, Vec<IgnoreRule>)> = Vec::new();
    for target in targets {
        if !target.is_absolute() {
            continue;
        }
        let Some(root) = primary_root(target) else {
            continue;
        };
        // Compare against the canonical root: the target may name a symlinked
        // spelling of it, or a file that does not exist yet.
        let Some(relative) = relative_to_root(target, &root) else {
            continue;
        };
        if is_aethyme_owned(&relative) {
            continue;
        }
        let index = match ignore_cache.iter().position(|(cached, _)| *cached == root) {
            Some(index) => index,
            None => {
                ignore_cache.push((root.clone(), load_ignore_rules(&root)));
                ignore_cache.len() - 1
            }
        };
        if ignored(&ignore_cache[index].1, &relative) {
            continue;
        }
        let edit = PrimaryEdit { root, relative };
        if !found.contains(&edit) {
            found.push(edit);
        }
    }
    found
}

/// Express `target` relative to the canonical `root`, resolving the deepest
/// existing ancestor first so a symlinked or not-yet-created path still maps.
fn relative_to_root(target: &Path, root: &Path) -> Option<String> {
    let mut missing: Vec<&std::ffi::OsStr> = Vec::new();
    let mut existing = target;
    let canonical = loop {
        if let Ok(canonical) = std::fs::canonicalize(existing) {
            break canonical;
        }
        missing.push(existing.file_name()?);
        existing = existing.parent()?;
    };
    let mut full = canonical;
    full.extend(missing.iter().rev());
    let relative = full.strip_prefix(root).ok()?;
    let text = relative.to_string_lossy().replace('\\', "/");
    (!text.is_empty()).then_some(text)
}
