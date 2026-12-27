//! Dropping dead waiters and stale claims.

use super::*;

impl State {
    pub(super) fn claim_for(&self, waiter: &Waiter) -> Option<&Claim> {
        self.claims
            .iter()
            .find(|claim| claim.members.contains(waiter))
    }

    pub(super) fn remove_stale_boot_markers(&self, directory: &Path) {
        for waiter in self
            .waiters
            .iter()
            .chain(self.claims.iter().flat_map(|claim| &claim.members))
        {
            waiter.remove_stale_marker(directory);
        }
    }

    pub(super) fn reap(&mut self, directory: &Path) {
        let retain_live = |waiter: &Waiter| {
            if waiter.alive(directory) {
                return true;
            }
            waiter.remove_stale_marker(directory);
            false
        };
        self.waiters.retain(retain_live);
        for claim in &mut self.claims {
            let every_member_is_live = claim.members.iter().all(retain_live);
            if claim.result.is_none() && !every_member_is_live {
                claim.result = Some(Completion::Fallback);
            }
            claim.members.retain(retain_live);
        }
        self.claims.retain(|claim| !claim.members.is_empty());
    }
}
