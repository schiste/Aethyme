//! Publishing changed counters.

use super::*;

impl Core {
    /// Publish what a reader could act on, and nothing else.
    ///
    /// - A worktree with no counter on disk gets its first one.
    /// - A changed worktree gets a new counter only if the claim for the
    ///   published one exists. Every stored answer was claimed first
    ///   (see [`super::changed_files_in`]), so without that claim no
    ///   stored answer names the published counter and none can be
    ///   reused. A command that claims it after this check runs Git after
    ///   the change arrived here, so its answer includes the change: the
    ///   change is settled either way and the worktree is marked clean.
    /// - A claim that cannot be read counts as a claim.
    pub(crate) fn flush(&mut self, directory: &Path) {
        for (key, watched) in &mut self.watching {
            let publish = match watched.published {
                None => Some(&self.stats.published_initial),
                Some(_) if !watched.changed => None,
                Some(published) => {
                    let name = claim_name(key, &format!("{}:{published}", self.epoch));
                    let claimed = match fs::symlink_metadata(directory.join(CLAIMS).join(name)) {
                        Ok(_) => true,
                        Err(error) => error.kind() != io::ErrorKind::NotFound,
                    };
                    if claimed {
                        Some(&self.stats.published_claimed)
                    } else {
                        Stats::bump(&self.stats.skipped_unclaimed);
                        watched.changed = false;
                        None
                    }
                }
            };
            let Some(reason) = publish else {
                continue;
            };
            let next = self.sequence + 1;
            let line = format!("{}:{next}", self.epoch);
            if write_atomically(&directory.join(SEEN).join(key), line.as_bytes()).is_ok() {
                self.sequence = next;
                // The superseded counter's claim can go: no answer
                // stored against that counter is reusable any more.
                if let Some(old) = watched.published {
                    let old = claim_name(key, &format!("{}:{old}", self.epoch));
                    hint(fs::remove_file(directory.join(CLAIMS).join(old)));
                }
                watched.published = Some(next);
                watched.changed = false;
                Stats::bump(reason);
            } else {
                // Kept marked: retried on the next round.
                Stats::bump(&self.stats.publish_failures);
            }
        }
    }
}
