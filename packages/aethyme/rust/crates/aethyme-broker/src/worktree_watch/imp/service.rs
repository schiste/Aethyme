//! The watch service.

use super::*;

/// The watcher as one unit of supervisor work. It owns a thread, because
/// counters must be published far more often than the supervisor ticks.
pub struct WorktreeWatchService {
    pub(super) directory: PathBuf,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) thread: Option<std::thread::JoinHandle<()>>,
}

impl WorktreeWatchService {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
        }
    }

    pub(super) fn ensure_thread(&mut self) {
        if self
            .thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
        {
            return;
        }
        let directory = self.directory.clone();
        let stop = Arc::clone(&self.stop);
        self.thread = std::thread::Builder::new()
            .name("worktree-watch".into())
            .spawn(move || {
                if let Err(error) = run(&directory, &stop) {
                    eprintln!("worktree watch stopped: {error}");
                }
            })
            .ok();
    }
}
