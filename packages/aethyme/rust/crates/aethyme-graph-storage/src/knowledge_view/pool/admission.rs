//! Coalesce concurrent cold misses before allocating a generation.
//! No waiter queue: callers can keep using validated read-through data.
use super::*;

pub enum Admission<'a> {
    Hit(Arc<Generation>),
    Building,
    Build(Build<'a>),
}

/// A reservation covers only a derived build. It never leases authored work.
pub struct Build<'a> {
    pool: &'a Pool,
    key: Key,
    epoch: u64,
}

impl Pool {
    pub fn prepare(&self, key: &Key) -> Result<Admission<'_>, Refusal> {
        let mut state = self.state.lock().map_err(|_| Refusal::Poisoned)?;
        if let Some(found) = state.entries.get(key) {
            return Ok(Admission::Hit(Arc::clone(found)));
        }
        if state.building.contains(key) {
            return Ok(Admission::Building);
        }
        if state.entries.len() + state.building.len() >= self.limit {
            return Err(Refusal::Full);
        }
        state.building.insert(key.clone());
        Ok(Admission::Build(Build {
            pool: self,
            key: key.clone(),
            epoch: state.next,
        }))
    }
}

impl Build<'_> {
    pub fn publish(self, generation: Arc<Generation>) -> Result<Arc<Generation>, Refusal> {
        if self.key != generation.key {
            return Err(Refusal::Stale);
        }
        self.pool.publish(self.epoch, generation)
    }
}

impl Drop for Build<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.pool.state.lock() {
            state.building.remove(&self.key);
        }
    }
}
