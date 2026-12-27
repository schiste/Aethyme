//! Placing worktrees on file-system streams.

use super::*;

/// Which stream watches a worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placement {
    /// Its own stream: its losses and errors concern only it.
    Own,
    /// The shared stream. `fell_back` when an own stream was allowed but
    /// the cap was reached or the own stream did not start.
    Shared { fell_back: bool },
}

/// The file-system streams behind the watcher: up to `own_cap` worktrees
/// on their own stream, the rest on one shared stream started on demand.
pub(crate) struct Streams {
    pub(super) sender: mpsc::Sender<Tagged>,
    pub(super) own_cap: usize,
    pub(super) own: HashMap<String, notify::RecommendedWatcher>,
    pub(super) shared: Option<notify::RecommendedWatcher>,
    /// Worktrees the shared stream watches.
    pub(super) on_shared: usize,
}

impl Streams {
    pub(crate) fn new(sender: mpsc::Sender<Tagged>, own_cap: usize) -> Self {
        Self {
            sender,
            own_cap,
            own: HashMap::new(),
            shared: None,
            on_shared: 0,
        }
    }

    /// Start watching one worktree: on its own stream while fewer than
    /// `own_cap` have one, otherwise (or when its own stream does not
    /// start) on the shared stream. `None` when neither watch started.
    pub(crate) fn watch(&mut self, key: &str, path: &Path) -> Option<Placement> {
        let own_allowed = self.own.len() < self.own_cap;
        if own_allowed && let Some(watcher) = self.start_own(key, path) {
            self.own.insert(key.to_string(), watcher);
            return Some(Placement::Own);
        }
        if self.shared.is_none() {
            let sender = self.sender.clone();
            self.shared =
                notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                    hint(sender.send((None, event)));
                })
                .ok();
        }
        let shared = self.shared.as_mut()?;
        shared.watch(path, RecursiveMode::Recursive).ok()?;
        self.on_shared += 1;
        Some(Placement::Shared {
            fell_back: self.own_cap > 0,
        })
    }

    fn start_own(&self, key: &str, path: &Path) -> Option<notify::RecommendedWatcher> {
        let sender = self.sender.clone();
        let source: Arc<str> = Arc::from(key);
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                hint(sender.send((Some(Arc::clone(&source)), event)));
            })
            .ok()?;
        watcher.watch(path, RecursiveMode::Recursive).ok()?;
        Some(watcher)
    }
}
