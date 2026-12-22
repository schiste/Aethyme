use super::ledger::{Status, read};
use super::*;

/// Mark every record whose current wording the owner approved.
pub(super) fn apply(root: &Path, common: &Path) -> Outcome<Value> {
    let snapshot = store::load(root).map_err(|_| "unavailable")?;
    let granted = granted(common)?;
    let mut reader = curate::passages::Reader::new(root);
    let mut ready = BTreeSet::new();
    let mut changed = Vec::new();
    for (id, entry) in &snapshot.entries {
        if !editorial::reviewable(entry)
            || !store::wording(entry).is_ok_and(|w| granted.contains(&w))
        {
            continue;
        }
        if reader.matches(entry) == Some(true) {
            ready.insert(id.clone());
        } else {
            changed.push(id);
        }
    }
    if ready.is_empty() {
        return Err(if changed.is_empty() {
            "approval_required"
        } else {
            "stale"
        });
    }
    let receipt = store::approve(root, &snapshot.revision, &ready).map_err(|e| {
        if e.contains("revision mismatch") || e.contains("publication race") {
            "stale"
        } else if e.contains("writer busy") {
            "unavailable"
        } else if e.contains("refused") {
            "denied"
        } else {
            "blocked"
        }
    })?;
    Ok(
        json!({"schema_version":1,"ok":true,"status":"ok","revision":receipt.revision,
        "result":{"approved":ready,"source_changed":changed,"publication_authorized":false}}),
    )
}

/// Official records in a candidate whose exact wording was approved here, or
/// was already official on the base.
pub fn approved(
    common: &Path,
    base: &store::Snapshot,
    snapshot: &store::Snapshot,
) -> Outcome<BTreeSet<String>> {
    let mut granted = granted(common)?;
    let official = |e: &&store::Entry| e.resource.as_ref().is_some_and(|r| r.authoritative());
    granted.extend(
        base.entries
            .values()
            .filter(official)
            .filter_map(|e| store::wording(e).ok()),
    );
    Ok(snapshot
        .entries
        .iter()
        .filter(|(_, e)| official(e) && store::wording(e).is_ok_and(|w| granted.contains(&w)))
        .map(|(id, _)| id.clone())
        .collect())
}

fn granted(common: &Path) -> Outcome<BTreeSet<String>> {
    Ok(read(common)?
        .questions
        .into_values()
        .filter(|q| q.status == Status::Approved)
        .map(|q| q.wording)
        .collect())
}
