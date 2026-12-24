//! Saved previews live in this checkout's own Git directory, which only its
//! owner writes, never in a shared temporary directory.
use super::*;
use crate::knowledge_service::curate::source::git;
use std::io::Write;
use std::time::{Duration, SystemTime};

/// A preview older than this is removed by the next publish.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

pub(super) fn directory(root: &Path) -> Result<PathBuf, Refusal> {
    let failed = (
        "unavailable",
        "The preview directory in this checkout's Git directory cannot be used.",
    );
    let found = git(root, &["rev-parse", "--absolute-git-dir"]).map_err(|_| failed)?;
    let mut dir = PathBuf::from(String::from_utf8_lossy(&found).trim_end_matches('\n'));
    for name in ["aethyme", "knowledge-publish"] {
        dir.push(name);
        // It may exist already. What matters is what is there afterwards.
        let _ = std::fs::create_dir(&dir);
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(("denied", "The preview directory is a link or a file.")),
            Err(_) => return Err(failed),
        }
    }
    Ok(dir)
}

/// Staged under a random name, created new and private, then renamed.
pub(super) fn save(dir: &Path, digest: &str, bytes: &[u8]) -> std::io::Result<()> {
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    staged.write_all(bytes)?;
    staged.persist(dir.join(format!("{digest}.json")))?;
    Ok(())
}

/// A link is not a saved preview.
pub(super) fn read(dir: &Path, digest: &str) -> Option<Vec<u8>> {
    let file = dir.join(format!("{digest}.json"));
    let meta = std::fs::symlink_metadata(&file).ok()?;
    meta.is_file().then(|| std::fs::read(&file).ok()).flatten()
}

/// Remove the preview just confirmed and any that nobody came back for.
pub(super) fn prune(dir: &Path, confirmed: Option<&str>) {
    if let Some(digest) = confirmed {
        let _ = std::fs::remove_file(dir.join(format!("{digest}.json")));
    }
    let now = SystemTime::now();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = entry.metadata().is_ok_and(|meta| {
            meta.is_file()
                && meta
                    .modified()
                    .is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age > KEPT))
        });
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
