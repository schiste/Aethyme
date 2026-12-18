//! Read a fresh checkout's files in parallel before Git checks them.
//!
//! JJ writes a colocated checkout's Git index without file metadata, so the
//! next Git command that refreshes the index opens and hashes every file, one
//! after the other. On an external volume that took a median of 22 s for
//! 17,457 files (2 to 33 s, six starts); read by eight threads first, the
//! same step took 4.6 s in all (3.7 to 5.5 s, three starts).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const THREADS: usize = 8;
/// A small checkout is hashed faster than the threads would pay off.
const MIN_FILES: usize = 2_000;
/// Files larger than this are few, and one read each is cheap for Git.
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const BUDGET: Duration = Duration::from_secs(15);

/// Read each of `files` (relative to `root`) once, so a later sequential read
/// finds it in memory. Only speed depends on it: a file that cannot be read
/// is left for Git to report. Never follows a link, and stops at the budget.
/// Returns how many files were read.
pub(crate) fn read_ahead(root: &Path, files: &[PathBuf]) -> usize {
    if files.len() < MIN_FILES {
        return 0;
    }
    let _span = crate::phase_telemetry::span("jj_workspace_read_ahead");
    read_all(root, files, Instant::now() + BUDGET)
}

fn read_all(root: &Path, files: &[PathBuf], deadline: Instant) -> usize {
    let next = AtomicUsize::new(0);
    let read = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..THREADS {
            scope.spawn(|| {
                let mut buffer = vec![0u8; 64 * 1024];
                while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if Instant::now() >= deadline {
                        break;
                    }
                    let path = root.join(file);
                    let small = std::fs::symlink_metadata(&path)
                        .is_ok_and(|found| found.is_file() && found.len() <= MAX_FILE_BYTES);
                    let Some(mut open) = small.then(|| std::fs::File::open(&path).ok()).flatten()
                    else {
                        continue;
                    };
                    while open.read(&mut buffer).is_ok_and(|bytes| bytes > 0) {}
                    read.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    read.into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_regular_files_only_and_stops_at_the_deadline() {
        let root = tempfile::tempdir().unwrap();
        let mut files = Vec::new();
        for index in 0..40 {
            let name = PathBuf::from(format!("file-{index}"));
            std::fs::write(root.path().join(&name), vec![b'x'; 100_000]).unwrap();
            files.push(name);
        }
        files.push(PathBuf::from("missing"));
        std::fs::create_dir(root.path().join("directory")).unwrap();
        files.push(PathBuf::from("directory"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("file-0", root.path().join("link")).unwrap();
            files.push(PathBuf::from("link"));
        }
        let later = Instant::now() + Duration::from_secs(60);
        assert_eq!(read_all(root.path(), &files, later), 40);
        assert_eq!(read_all(root.path(), &files, Instant::now()), 0);
        assert_eq!(read_ahead(root.path(), &files), 0, "a small checkout");
    }
}
