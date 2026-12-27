//! How many linked checkouts the repository may hold.

use super::*;

impl Broker {
    pub(super) fn configured_worktree_minimum(
        &self,
        source: WorktreeRootSource,
    ) -> Result<Option<u64>, BrokerOpError> {
        if source != WorktreeRootSource::RepositoryConfig {
            return Ok(None);
        }
        crate::worktree_location::WorktreeLocationConfig::load(&self.main_root)
            .map(|config| config.map(|settings| settings.min_free_bytes()))
            .map_err(|reason| BrokerOpError::WorktreeRootUnavailable {
                path: self.main_root.join(".aethyme/config.toml"),
                reason,
            })
    }

    pub(super) fn worktree_checkout_limit(&self) -> Result<Option<(usize, u32)>, BrokerOpError> {
        // Every live start reservation is a checkout with no session row yet
        // (its start releases it once the row is committed); count each so
        // concurrent starts outside the lifecycle claim cannot overshoot the
        // limit. A reservation whose `worktree add` already registered the
        // checkout is counted twice until its row lands: conservative, and
        // only for that short window.
        let in_flight = crate::start_reservation::live_reserved_paths(&self.main_root).len();
        let usage = self
            .worktree_checkout_usage()?
            .map(|(count, maximum)| (count + in_flight, maximum));
        if let Some((count, maximum)) = usage {
            // Passes too short to list checkouts read this to see pressure.
            self.record_checkout_usage(count, maximum);
        }
        Ok(usage.filter(|(count, maximum)| *count >= *maximum as usize))
    }

    /// Registered linked checkouts and the allocation limit `start` enforces,
    /// or `None` when the limit is disabled.
    pub(crate) fn worktree_checkout_usage(&self) -> Result<Option<(usize, u32)>, BrokerOpError> {
        // Invalid placement configuration already has a documented host-root
        // fallback and diagnostic. Keep that behavior, with the bounded
        // default rather than letting invalid policy disable admission.
        let config = match crate::worktree_location::WorktreeLocationConfig::load(&self.main_root) {
            Ok(Some(config)) => config,
            Ok(None) | Err(_) => crate::worktree_location::WorktreeLocationConfig::default(),
        };
        let maximum = config.max_checkouts();
        if maximum == 0 {
            return Ok(None);
        }
        // Count every linked registration, including prunable ones and other
        // placement roots, without opening or recursively sizing any checkout:
        // one read of `<common>/worktrees/`, the records `git worktree list`
        // enumerates. That listing also inspects every checkout, which took
        // about 20 s over 884 checkouts on an external volume and starved the
        // bounded removal passes that ask this. It stays the fallback when the
        // registrations cannot be read.
        if let Some(count) = self.registered_linked_checkout_count() {
            return Ok(Some((count, maximum)));
        }
        let count = self.repo.worktree_inventory()?.len().saturating_sub(1);
        Ok(Some((count, maximum)))
    }

    /// Linked-checkout registrations under `<common>/worktrees/`, or `None`
    /// when that directory cannot be read completely.
    pub(crate) fn registered_linked_checkout_count(&self) -> Option<usize> {
        let common = self.repo.git_common_dir().ok()?;
        match std::fs::read_dir(common.join("worktrees")) {
            Ok(entries) => {
                let mut count = 0usize;
                for entry in entries {
                    if entry.ok()?.file_type().ok()?.is_dir() {
                        count += 1;
                    }
                }
                Some(count)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(0),
            Err(_) => None,
        }
    }
}
