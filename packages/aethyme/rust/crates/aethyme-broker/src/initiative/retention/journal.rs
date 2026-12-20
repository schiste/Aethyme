use super::*;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Tombstone {
    pub owner: i64,
    pub revision: u64,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Rehearsal {
    pub generation: String,
    pub tombstones: BTreeMap<String, Tombstone>,
    pub simulated_bytes: u64,
    pub phase: Option<Status>,
}

impl Rehearsal {
    /// Bounded replay. Every step compares a freshly built plan. The generation
    /// binds the roots, the original GC digest, every reference and owner.
    pub fn apply(&mut self, reviewed: &Plan, current: &Plan, budget: usize) -> io::Result<()> {
        let _span = crate::phase_telemetry::span("initiative_gc_rehearse");
        if reviewed != current
            || reviewed.phase != Status::Eligible
            || reviewed.generation.is_empty()
            || (!self.generation.is_empty() && self.generation != current.generation)
            || budget == 0
        {
            return Err(io::Error::other("stale or ineligible plan"));
        }
        let eligible = &current.pressure.eligible;
        let mut sum = 0u64;
        for (id, t) in &self.tombstones {
            if t.sha256 != *id
                || t.owner != current.session
                || t.revision != current.revision
                || eligible.get(id) != Some(&t.bytes)
            {
                return Err(io::Error::other("invalid tombstone"));
            }
            sum = sum
                .checked_add(t.bytes)
                .ok_or_else(|| io::Error::other("journal overflow"))?;
        }
        if sum != self.simulated_bytes
            || eligible
                .values()
                .try_fold(0u64, |acc, n| acc.checked_add(*n))
                != Some(current.pressure.eligible_bytes)
        {
            return Err(io::Error::other("inconsistent byte counts"));
        }
        self.generation = current.generation.clone();
        let mut remaining = budget;
        for (id, bytes) in eligible {
            if self.tombstones.contains_key(id) {
                continue;
            }
            self.tombstones.insert(
                id.clone(),
                Tombstone {
                    owner: current.session,
                    revision: current.revision,
                    sha256: id.clone(),
                    bytes: *bytes,
                },
            );
            self.simulated_bytes += bytes;
            remaining -= 1;
            if remaining == 0 {
                break;
            }
        }
        self.phase = Some(
            if self.tombstones.len() == eligible.len() && current.pressure.blocked == 0 {
                Status::Reclaimed
            } else {
                Status::Eligible
            },
        );
        Ok(())
    }
}
