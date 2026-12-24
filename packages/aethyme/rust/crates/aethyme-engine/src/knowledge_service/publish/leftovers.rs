//! What an interrupted publish leaves behind: a clone, or a staged file that
//! `git add -f .aethyme/knowledge` would commit. Only those exact names, only
//! where publish itself writes, only after a day, and never through a link.
use super::*;
use std::time::{Duration, SystemTime};

const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

pub(super) fn sweep(scratch: &Path, root: &Path) {
    let _span = crate::phase_spans::span("knowledge_publish_sweep");
    remove(scratch, "knowledge-publish-", true);
    let outer = root.join(".aethyme");
    let catalogue = outer.join("knowledge");
    if real_directory(&outer) {
        remove(&catalogue, ".publish-", false);
    }
}

fn real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// Entries named `prefix` and the six random characters a staged name gets.
fn remove(dir: &Path, prefix: &str, directories: bool) {
    if !real_directory(dir) {
        return;
    }
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let ours = name
            .to_str()
            .and_then(|name| name.strip_prefix(prefix))
            .is_some_and(|tail| tail.len() == 6 && tail.bytes().all(|b| b.is_ascii_alphanumeric()));
        // A directory entry's metadata describes a link, never its target.
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let age = meta
            .modified()
            .map(|at| SystemTime::now().duration_since(at));
        if !ours || !matches!(age, Ok(Ok(age)) if age > KEPT) {
            continue;
        }
        if directories && meta.is_dir() {
            let _ = std::fs::remove_dir_all(entry.path());
        } else if !directories && meta.is_file() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
