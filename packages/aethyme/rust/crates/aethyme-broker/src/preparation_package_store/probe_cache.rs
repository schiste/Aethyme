//! The cache of runtime probes.

use super::*;

/// Where a checkout keeps its runtime-probe cache: inside its own Git
/// directory (`.git/` or the linked worktree's `gitdir`), so it is never part
/// of the working tree and goes away with the checkout.
pub(crate) fn probe_cache_path(root: &Path) -> Option<PathBuf> {
    const FILE: &str = "aethyme-runtime-probes.json";
    let dot_git = root.join(".git");
    let metadata = fs::symlink_metadata(&dot_git).ok()?;
    if metadata.is_dir() {
        return Some(dot_git.join(FILE));
    }
    if !metadata.is_file() || metadata.len() > 4096 {
        return None;
    }
    let text = fs::read_to_string(&dot_git).ok()?;
    let gitdir = text
        .lines()
        .find_map(|line| line.strip_prefix("gitdir: "))?;
    let gitdir = Path::new(gitdir.trim());
    let gitdir = if gitdir.is_absolute() {
        gitdir.to_path_buf()
    } else {
        root.join(gitdir)
    };
    fs::symlink_metadata(&gitdir)
        .ok()
        .filter(fs::Metadata::is_dir)
        .map(|_| gitdir.join(FILE))
}

/// One cached probe result: the output digest and extract a preparation got
/// from exactly this executable and command.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct CachedProbe {
    pub(crate) sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) summary: Option<String>,
    pub(crate) recorded_at_ms: i64,
}

/// The cache key for a probe: runtime name, full command, and the resolved
/// executable's canonical path, size and modification time.
pub(crate) fn probe_cache_key(
    name: &str,
    command: &[String],
    identity: &RuntimeIdentity,
) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(name.as_bytes());
    for argument in command {
        hasher.update([0]);
        hasher.update(argument.as_bytes());
    }
    hasher.update([1]);
    if let Some(executable) = &identity.executable {
        hasher.update(executable.to_string_lossy().as_bytes());
    }
    hasher.update(identity.size.unwrap_or(0).to_le_bytes());
    hasher.update(identity.modified_ns.unwrap_or(0).to_le_bytes());
    format!("{:x}", hasher.finalize())
}

/// Parse a probe cache file's bytes; anything unreadable is an empty cache.
pub(crate) fn parse_probe_cache(bytes: &[u8]) -> std::collections::BTreeMap<String, CachedProbe> {
    serde_json::from_slice(bytes).unwrap_or_default()
}

/// Replace the checkout's probe cache atomically.
pub(crate) fn write_probe_cache(
    path: &Path,
    entries: &std::collections::BTreeMap<String, CachedProbe>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("the probe cache path has no parent"))?;
    let bytes = serde_json::to_vec(entries).map_err(io::Error::other)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    std::io::Write::write_all(&mut file, &bytes)?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}
