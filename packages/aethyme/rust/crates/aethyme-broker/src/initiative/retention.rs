//! Read-only companion to the broker GC plan. Apply only advances a rehearsal journal.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

mod journal;
pub use journal::{Rehearsal, Tombstone};
mod snapshot;
#[cfg(test)]
mod tests;

/// One trusted snapshot of all authorized worktree and collection roots.
/// Empty generations, gaps or missing worktrees are never negative evidence.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Roots {
    pub generation: String,
    pub complete: bool,
    pub missing_worktrees: BTreeSet<i64>,
    pub pins: BTreeSet<String>,
    pub drafts: BTreeSet<String>,
    pub collection_references: BTreeSet<String>,
    pub exceptions: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Pressure {
    pub scanned: usize,
    pub blocked: usize,
    pub exceptions: usize,
    pub logical_bytes: u64,
    pub eligible_bytes: u64,
    pub eligible: BTreeMap<String, u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub generation: String,
    pub session: i64,
    pub revision: u64,
    pub phase: Status,
    pub grace_until_ms: i64,
    pub pressure: Pressure,
}

#[derive(Serialize)]
struct Record {
    item: Initiative,
    cleaned_at: Option<i64>,
}

#[derive(Serialize)]
struct Snapshot<'a> {
    gc_digest: &'a str,
    roots: &'a Roots,
    records: BTreeMap<i64, Record>,
}

impl Snapshot<'_> {
    fn plan(&self, session: i64, now: i64, grace: i64) -> io::Result<Plan> {
        let roots = self.roots;
        if self.gc_digest.is_empty()
            || !roots.complete
            || roots.generation.is_empty()
            || !roots.missing_worktrees.is_empty()
            || grace <= 0
        {
            return Err(io::Error::other("incomplete retention inventory"));
        }
        let record = self
            .records
            .get(&session)
            .ok_or_else(|| io::Error::other("unknown owner"))?;
        let item = &record.item;
        let archived = record
            .cleaned_at
            .filter(|at| {
                *at > 0 && *at <= now && item.status == Status::Distilled && item.closure.is_some()
            })
            .ok_or_else(|| io::Error::other("still active or unarchived"))?;
        let deadline = archived
            .checked_add(grace)
            .ok_or_else(|| io::Error::other("grace overflow"))?;
        let mut phase = if now == archived {
            Status::Archived
        } else {
            Status::Grace
        };
        let mut pressure = Pressure {
            scanned: 0,
            blocked: 0,
            exceptions: 0,
            logical_bytes: 0,
            eligible_bytes: 0,
            eligible: BTreeMap::new(),
        };
        let shared: BTreeSet<_> = self
            .records
            .iter()
            .filter(|(id, _)| **id != session)
            .flat_map(|(_, record)| record.item.artifacts.iter().map(|a| &a.sha256))
            .collect();
        let mut unique = BTreeMap::new();
        for a in &item.artifacts {
            pressure.logical_bytes = pressure
                .logical_bytes
                .checked_add(a.bytes)
                .ok_or_else(|| io::Error::other("size overflow"))?;
            if unique
                .insert(&a.sha256, (a.bytes, a.retention))
                .is_some_and(|meta| meta != (a.bytes, a.retention))
            {
                return Err(io::Error::other("ambiguous payload"));
            }
        }
        for (digest, (bytes, retention)) in unique {
            pressure.scanned += 1;
            if roots.exceptions.contains_key(digest) {
                pressure.exceptions += 1;
            }
            if now < deadline
                || item.retention != Retention::Transient
                || retention != Retention::Transient
                || shared.contains(digest)
                || roots.pins.contains(digest)
                || roots.drafts.contains(digest)
                || roots.collection_references.contains(digest)
                || roots.exceptions.contains_key(digest)
            {
                pressure.blocked += 1;
                continue;
            }
            pressure.eligible.insert(digest.clone(), bytes);
            pressure.eligible_bytes += bytes;
        }
        if !pressure.eligible.is_empty() {
            phase = Status::Eligible;
        }
        let generation = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(self, session, deadline, phase))?)
        );
        Ok(Plan {
            generation,
            session,
            revision: item.revision,
            phase,
            grace_until_ms: deadline,
            pressure,
        })
    }
}
