//! Atomically published in-process catalogue generations. An Arc is a reader
//! pin. The pool owns no filesystem paths and can only reclaim its own entries.
mod admission;
use super::{Generation, Key};
pub use admission::{Admission, Build};
#[cfg(test)]
mod tests;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Stale,
    Full,
    Poisoned,
}

#[derive(Default)]
struct State {
    next: u64,
    building: std::collections::BTreeSet<Key>,
    entries: BTreeMap<Key, Arc<Generation>>,
}

pub struct Pool {
    limit: usize,
    state: Mutex<State>,
}

#[derive(Default, Debug)]
pub struct Inspection {
    pub resident: usize,
    pub pinned: usize,
    pub building: usize,
    pub selected: usize,
    pub removed: usize,
}

impl Pool {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            state: Mutex::default(),
        }
    }

    /// Capture a publication ticket before an expensive build outside the lock.
    pub fn inspect_key(&self, key: &Key) -> Result<(u64, Option<Arc<Generation>>), Refusal> {
        let state = self.state.lock().map_err(|_| Refusal::Poisoned)?;
        Ok((state.next, state.entries.get(key).cloned()))
    }

    /// A concurrent publisher for the same key wins without replacing its
    /// readers. Reject work begun before the last cleanup epoch.
    pub fn publish(
        &self,
        epoch: u64,
        generation: Arc<Generation>,
    ) -> Result<Arc<Generation>, Refusal> {
        let mut state = self.state.lock().map_err(|_| Refusal::Poisoned)?;
        if state.next != epoch {
            return Err(Refusal::Stale);
        }
        if let Some(existing) = state.entries.get(&generation.key) {
            return Ok(Arc::clone(existing));
        }
        if state.entries.len() >= self.limit
            || (!state.building.contains(&generation.key)
                && state.entries.len() + state.building.len() >= self.limit)
        {
            return Err(Refusal::Full);
        }
        state
            .entries
            .insert(generation.key.clone(), Arc::clone(&generation));
        Ok(generation)
    }

    /// Scan at most the configured resident limit, release up to budget items.
    /// Drop potentially large posting sets only after releasing the mutex.
    pub fn reclaim(&self, budget: usize, dry_run: bool) -> Result<Inspection, Refusal> {
        let mut retired = Vec::new();
        let mut state = self.state.lock().map_err(|_| Refusal::Poisoned)?;
        let mut report = Inspection {
            resident: state.entries.len(),
            building: state.building.len(),
            ..Default::default()
        };
        let mut keys = Vec::new();
        for (key, item) in &state.entries {
            if Arc::strong_count(item) > 1 {
                report.pinned += 1;
            } else if keys.len() < budget {
                keys.push(key.clone());
            }
        }
        report.selected = keys.len();
        if !dry_run && !keys.is_empty() {
            state.next = state.next.checked_add(1).ok_or(Refusal::Stale)?;
            for key in keys {
                if let Some(old) = state.entries.remove(&key) {
                    retired.push(old);
                }
            }
        }
        drop(state);
        report.removed = retired.len();
        Ok(report)
    }
}
