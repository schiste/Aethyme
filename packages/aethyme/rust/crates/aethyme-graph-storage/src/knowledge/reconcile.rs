//! Offline optimistic integration of three reviewed snapshots. No custom Git driver.
use super::*;
use aethyme_graph_schema::knowledge::Relation;
mod fields;
mod merge;
#[cfg(test)]
mod tests;

#[derive(Debug, Default, Serialize)]
pub struct Review {
    pub conflicts: BTreeSet<String>,
    pub changes: BTreeSet<String>,
    pub compared: usize,
    pub independent: usize,
    pub elapsed_us: u128,
    #[serde(skip)]
    pub candidate: BTreeMap<String, Entry>,
}

#[derive(Debug, Serialize)]
pub struct Integration {
    pub review: Review,
    pub receipt: Option<Receipt>,
}

/// Explicit trusted manifest digests, obtained by the caller from reviewed Git trees.
pub struct Tree<'a> {
    pub root: &'a Path,
    pub revision: &'a str,
}

pub fn compare(base: &Snapshot, ours: &Snapshot, theirs: &Snapshot) -> Result<Review> {
    let started = std::time::Instant::now();
    for tree in [base, ours, theirs] {
        tree.validate()?;
    }
    let mut review = Review::default();
    let ids: BTreeSet<_> = base
        .entries
        .keys()
        .chain(ours.entries.keys())
        .chain(theirs.entries.keys())
        .collect();
    for id in ids {
        review.compared += 1;
        let old = base.entries.get(id);
        let left = ours.entries.get(id);
        let right = theirs.entries.get(id);
        let merged = if left == right || right == old {
            left.cloned()
        } else if left == old {
            review.independent += 1;
            right.cloned()
        } else if let (Some(b), Some(l), Some(r)) = (old, left, right) {
            Some(review.combine(b, l, r)?)
        } else {
            let reason = if old.is_none() {
                "collision"
            } else {
                "remove-versus-use"
            };
            review.conflicts.insert(format!("{id}.{reason}"));
            left.cloned()
        };
        if merged.as_ref() != left {
            let action = match (left, &merged) {
                (None, _) => "create",
                (_, None) => "remove",
                _ => "update",
            };
            review.changes.insert(format!("{action} {id}"));
        }
        if let Some(record) = merged {
            review.candidate.insert(id.clone(), record);
        }
    }
    review.check_combined(base);
    review.elapsed_us = started.elapsed().as_micros();
    Ok(review)
}

/// The current snapshot is rechecked under the publication lock after the merge.
pub fn integrate(
    base: Tree<'_>,
    ours: Tree<'_>,
    theirs: Tree<'_>,
    key: &str,
    dry: bool,
) -> Result<Integration> {
    if !dry
        && (std::env::var("AETHYME_KNOWLEDGE_K5").as_deref() != Ok("1")
            || std::env::var("AETHYME_KNOWLEDGE_K2").as_deref() != Ok("1"))
    {
        return Err("integration disabled".into());
    }
    if key.trim().is_empty() {
        return Err("empty request key".into());
    }
    let start = std::time::Instant::now();
    let mut current = load(ours.root)?;
    let request = codec::digest(key.as_bytes());
    let fingerprint = codec::digest(&codec::line(
        &serde_json::json!({"merge":[base.revision,ours.revision,theirs.revision]}),
    )?);
    if let Some(previous) = current.manifest.requests.get(&request) {
        if previous != &fingerprint {
            return Err("idempotency key conflict".into());
        }
        return Ok(Integration {
            review: Review::default(),
            receipt: Some(Receipt {
                revision: current.revision,
                duplicate: true,
                ..Default::default()
            }),
        });
    }
    if current.revision != ours.revision {
        return Err("stale local revision".into());
    }
    let ancestor = verify(base.root, base.revision)?;
    let incoming = verify(theirs.root, theirs.revision)?;
    let review = compare(&ancestor, &current, &incoming)?;
    if !review.conflicts.is_empty() {
        return Ok(Integration {
            review,
            receipt: None,
        });
    }
    for (id, hash) in incoming.manifest.requests {
        if current
            .manifest
            .requests
            .get(&id)
            .is_some_and(|known| known != &hash)
            || id == request
        {
            return Err("divergent operation history".into());
        }
        current.manifest.requests.insert(id, hash);
    }
    current.manifest.requests.insert(request, fingerprint);
    current.entries = review.candidate.clone();
    let mut receipt = Receipt {
        diff: review.changes.iter().cloned().collect(),
        recovery_us: start.elapsed().as_micros(),
        ..Default::default()
    };
    disk::publish(ours.root, &mut current, &mut receipt, dry, false)?;
    Ok(Integration {
        review,
        receipt: Some(receipt),
    })
}

#[cfg(all(test, unix))]
mod publication_tests;
