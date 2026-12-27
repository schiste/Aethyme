//! Walking a tree to total its size.

use super::*;

/// What a walk found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub bytes: u64,
    pub entries: u64,
    pub oldest_ms: u64,
    pub newest_ms: u64,
}

impl Usage {
    pub(super) fn add(&mut self, metadata: &fs::Metadata) {
        self.entries += 1;
        self.bytes += allocated(metadata);
        let modified = mtime_ms(metadata);
        self.newest_ms = self.newest_ms.max(modified);
        self.oldest_ms = if self.oldest_ms == 0 {
            modified
        } else {
            self.oldest_ms.min(modified)
        };
    }
}

/// Walk `pending` until it is empty (`true`) or `deadline` passes
/// (`false`, with `pending` and `usage` holding where it stopped). Never
/// follows a symbolic link and never enters another device than `root_device`.
/// `beat` is called at least every `beat_every` ([`BEAT_EVERY`] in the
/// worker).
pub fn walk_until(
    pending: &mut Vec<PathBuf>,
    usage: &mut Usage,
    root_device: u64,
    deadline: Instant,
    beat_every: Duration,
    beat: &mut dyn FnMut(),
) -> bool {
    let mut last_beat = Instant::now();
    while let Some(next) = pending.pop() {
        WALKS.with(|walks| walks.set(walks.get() + 1));
        if let Ok(metadata) = fs::symlink_metadata(&next)
            && device(&metadata) == root_device
        {
            usage.add(&metadata);
            if metadata.is_dir()
                && let Ok(entries) = fs::read_dir(&next)
            {
                pending.extend(entries.flatten().map(|entry| entry.path()));
            }
        }
        if last_beat.elapsed() >= beat_every {
            beat();
            last_beat = Instant::now();
        }
        if Instant::now() >= deadline && !pending.is_empty() {
            return false;
        }
    }
    true
}

/// Names in a directory (UTF-8 only; others are left alone and unmeasured).
pub(crate) fn read_names(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(path)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// Marks a name in a walk's `children_left` as a foreign entry under a
/// recovery-archive directory: walked so its bytes count into the class
/// total, never recorded as a child. A file name never holds a NUL.
pub(super) const FOREIGN_CHILD: &str = "\u{0}foreign\u{0}";
