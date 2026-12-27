//! Which catalogue revisions this build already found canonical. Checking that
//! each record is in canonical form means serializing it again, which was most
//! of a read. The answer depends only on the record bytes, and a revision names
//! them through the shard digests that every read still verifies. So a marker
//! per build and revision lets later reads skip that one check. A marker that
//! is missing, edited, linked or writable by others is ignored, never trusted.
use super::*;
use std::path::PathBuf;

/// More markers than this and all are dropped: they are cheap to make again.
const CAPACITY: usize = 64;

pub(super) struct Marker {
    file: PathBuf,
    text: String,
}

/// Load for serving a read. Writes and verification use [`load`](super::load).
pub fn load_served(root: &Path) -> Result<Snapshot> {
    let cache = crate::main_graph::host_cache_base();
    super::load(root, cache.map(|base| base.join("knowledge-verified")))
}

impl Marker {
    /// The running binary is part of the name: another build checks again.
    pub(super) fn of(cache: &Path, revision: &str) -> Option<Self> {
        let binary = fs::metadata(std::env::current_exe().ok()?).ok()?;
        let built = binary.modified().ok()?;
        let built = built.duration_since(std::time::UNIX_EPOCH).ok()?;
        let version = env!("CARGO_PKG_VERSION");
        let name = format!("{revision}-{version}-{}-{}", binary.len(), built.as_nanos());
        Some(Self {
            file: cache.join(&name),
            text: name,
        })
    }

    pub(super) fn holds(&self) -> bool {
        let private = |path: &Path| {
            let meta = fs::symlink_metadata(path).ok()?;
            #[cfg(unix)]
            if std::os::unix::fs::MetadataExt::mode(&meta) & 0o022 != 0 {
                return None;
            }
            Some(meta)
        };
        let Some(parent) = self.file.parent() else {
            return false;
        };
        private(parent).is_some_and(|meta| meta.is_dir())
            && private(&self.file)
                .is_some_and(|meta| meta.is_file() && meta.len() == self.text.len() as u64)
            && fs::read(&self.file).is_ok_and(|bytes| bytes == self.text.as_bytes())
    }

    /// Best effort: without a marker the next read checks every record again.
    /// The rename publishes a whole marker or none to concurrent readers.
    pub(super) fn record(&self) {
        let Some(parent) = self.file.parent() else {
            return;
        };
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        if builder.create(parent).is_err() {
            return;
        }
        let entries = fs::read_dir(parent).into_iter().flatten().flatten();
        let old = entries.map(|entry| entry.path()).collect::<Vec<_>>();
        if old.len() >= CAPACITY {
            for path in old {
                let _ = fs::remove_file(path);
            }
        }
        let partial = parent.join(format!(".partial-{}", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        // Whatever the umask: a marker others may write is not trusted.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let written = options
            .open(&partial)
            .and_then(|mut file| std::io::Write::write_all(&mut file, self.text.as_bytes()));
        if written.is_err() || fs::rename(&partial, &self.file).is_err() {
            let _ = fs::remove_file(&partial);
        }
    }
}

#[cfg(test)]
mod tests;
