//! The staleness check, run beside the work whose answer it qualifies.
//!
//! The check is several short Git commands that need nothing from the search,
//! so a caller starts it first and collects the result when the answer is
//! ready. Dropping an unfinished probe detaches it: it only reads.
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

use super::{Staleness, detect};

/// A staleness check in progress for one checkout.
pub struct Probe {
    repo: PathBuf,
    running: Option<JoinHandle<Option<Staleness>>>,
}

impl Probe {
    pub fn start(repo: &Path) -> Self {
        let checked = repo.to_path_buf();
        let running = std::thread::Builder::new()
            .name("source-staleness".into())
            .spawn(move || detect(&checked))
            .ok();
        Probe {
            repo: repo.to_path_buf(),
            running,
        }
    }

    pub fn repo(&self) -> &Path {
        &self.repo
    }

    /// Wait for the verdict. If the worker could not start or panicked,
    /// run the check here so the answer still gets its warning.
    pub fn finish(self) -> (PathBuf, Option<Staleness>) {
        let staleness = match self.running {
            Some(running) => running.join().unwrap_or_else(|_| detect(&self.repo)),
            None => detect(&self.repo),
        };
        (self.repo, staleness)
    }
}
