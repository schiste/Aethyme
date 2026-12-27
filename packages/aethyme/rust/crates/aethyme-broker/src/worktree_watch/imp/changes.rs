//! Recording changes.

use super::*;

impl Core {
    /// Mark every worktree on the shared stream changed. Worktrees on
    /// their own stream are not: the shared stream never watched them.
    pub(crate) fn change_shared(&mut self) {
        Stats::bump(&self.stats.rescans);
        for watched in self.watching.values_mut() {
            if watched.placement != Placement::Own {
                watched.changed = true;
            }
        }
    }

    /// Mark one worktree changed, if it is still watched.
    pub(super) fn change(&mut self, key: &str) {
        if let Some(watched) = self.watching.get_mut(key) {
            watched.changed = true;
        }
    }

    /// Take one event. `source` names the worktree whose own stream
    /// reported it, or is `None` for the shared stream.
    pub(crate) fn record(&mut self, source: Option<&str>, event: notify::Result<notify::Event>) {
        Stats::bump(&self.stats.events_received);
        let event = match event {
            Ok(event) if !event.need_rescan() => event,
            // An error or a flagged loss: nothing is known about anything
            // the stream watches. A flagged loss covers the directories of
            // the stream that lost events, never another stream's.
            _ => {
                match source {
                    Some(key) => {
                        Stats::bump(&self.stats.rescans_scoped);
                        self.change(key);
                    }
                    None => self.change_shared(),
                }
                return;
            }
        };
        // Reads are reported on Linux (inotify opens and closes), and a lease
        // scan itself reads the worktree: only changes move a counter.
        if matches!(event.kind, notify::EventKind::Access(_)) {
            Stats::bump(&self.stats.events_ignored);
            return;
        }
        // A worktree's own stream reports changes under that worktree
        // only, whatever path form the event carries.
        if let Some(key) = source {
            self.change(key);
            return;
        }
        for path in &event.paths {
            for watched in self.watching.values_mut() {
                if path.starts_with(&watched.path) {
                    watched.changed = true;
                }
            }
        }
    }
}
