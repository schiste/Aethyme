//! What the staleness check reads from the checkout.

use std::path::Path;
use std::process::Command;

pub(super) fn git(repo: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

pub(super) fn canonical(repo: &Path, dir: &str) -> std::path::PathBuf {
    let path = Path::new(dir);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        repo.join(path)
    };
    path.canonicalize().unwrap_or(path)
}
