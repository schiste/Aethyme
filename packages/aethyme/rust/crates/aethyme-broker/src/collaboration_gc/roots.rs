//! Collecting the live roots.

use super::*;

/// Shared root discovery for GC and identity replay. Callers hold the archive
/// barrier and, when needed, their existing SQLite snapshot. No lock is opened.
pub(super) fn live_closure(store: &CollaborationStore, now: i64) -> Result<Closure<'_>, GcError> {
    live_closure_with_identity_limit(store, now, None)
}

pub(super) fn collect_live_roots<T>(
    rows: impl Iterator<Item = rusqlite::Result<T>>,
    remaining: &mut Option<usize>,
) -> Result<Vec<T>, GcError> {
    let mut roots = Vec::new();
    for row in rows {
        if let Some(remaining) = remaining {
            if *remaining == 0 {
                return Err(GcError::IdentityRootLimit);
            }
            *remaining -= 1;
        }
        roots.push(row?);
    }
    Ok(roots)
}

fn live_closure_with_identity_limit(
    store: &CollaborationStore,
    now: i64,
    identity_revision_limit: Option<usize>,
) -> Result<Closure<'_>, GcError> {
    let connection = store.read_connection();
    let mut live = Closure::with_identity_revision_limit(store, identity_revision_limit);
    // Durable explicit enrollment retains its descriptor and both identity anchors, even
    // after independent capture roots are released. No revision index is a root.
    live.approved_project_binding()?;
    let roots: Vec<(String, Option<String>)> = collect_live_roots(
        connection
            .prepare(
                "SELECT operation_id, lineage_record_id FROM retention_roots
             WHERE kind = 'contribution' AND released_ms IS NULL
               AND (until_ms IS NULL OR until_ms > ?1)",
            )?
            .query_map([now], |row| Ok((row.get(0)?, row.get(1)?)))?,
        &mut live.identity_roots_remaining,
    )?;
    for (operation, lineage) in &roots {
        match lineage {
            Some(lineage) => live.contribution(lineage)?,
            None => live.problems.push(format!(
                "the root of capture {operation} names no contribution"
            )),
        }
        let receipt: Option<String> = connection
            .query_row(
                "SELECT receipt_sha256 FROM capture_receipts WHERE operation_id = ?1",
                [operation],
                |row| row.get(0),
            )
            .optional()?;
        match receipt.as_deref().and_then(parse_hex_digest) {
            Some(digest) => live.object(digest, RetentionClass::Receipt),
            None => live
                .problems
                .push(format!("the receipt of capture {operation} is not indexed")),
        }
    }
    let leases: Vec<(String, String)> = collect_live_roots(
        connection
            .prepare(
                "SELECT target_kind, target FROM reader_leases
             WHERE released_ms IS NULL AND until_ms > ?1",
            )?
            .query_map([now], |row| Ok((row.get(0)?, row.get(1)?)))?,
        &mut live.identity_roots_remaining,
    )?;
    for (kind, target) in &leases {
        if kind == "snapshot" {
            live.snapshot(target)?;
        } else {
            live.contribution(target)?;
        }
    }
    let pins: Vec<(String, String)> = collect_live_roots(
        connection
            .prepare(
                "SELECT class, object_sha256 FROM object_pins
             WHERE released_ms IS NULL AND (until_ms IS NULL OR until_ms > ?1)",
            )?
            .query_map([now], |row| Ok((row.get(0)?, row.get(1)?)))?,
        &mut live.identity_roots_remaining,
    )?;
    for (class, digest) in &pins {
        let class = if class == "analysis_view" {
            RetentionClass::AnalysisView
        } else {
            RetentionClass::CitedEvidence
        };
        match parse_hex_digest(digest) {
            Some(digest) => live.object(digest, class),
            None => live.problems.push(format!("pin of {digest} is malformed")),
        }
    }
    // L5 roots do not expire with a worker or capture lease. Explicit owner
    // release of an inactive revision is their only reclamation boundary.
    let target_roots: Vec<(String, String)> = collect_live_roots(
        connection
            .prepare("SELECT kind, reference FROM local_target_roots")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?,
        &mut live.identity_roots_remaining,
    )?;
    for (kind, reference) in target_roots {
        match kind.as_str() {
            "snapshot" => live.snapshot(&reference)?,
            "contribution" => live.contribution(&reference)?,
            "object" => match parse_hex_digest(&reference) {
                Some(digest) => live.object(digest, RetentionClass::Record),
                None => live
                    .problems
                    .push(format!("target root {reference} is malformed")),
            },
            _ => live
                .problems
                .push(format!("unknown target root kind {kind}")),
        }
    }
    // Native gate jobs retain exact source and records independently of target
    // release. Only an explicit release for a prepared (abandoned) or completed
    // job retires these edges; dispatching and unknown jobs remain rooted.
    let native_roots: Vec<(String, String)> = collect_live_roots(
        connection
            .prepare(NATIVE_LIVE_ROOTS_SQL)?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?,
        &mut live.identity_roots_remaining,
    )?;
    for (kind, reference) in native_roots {
        match kind.as_str() {
            "snapshot" => live.snapshot(&reference)?,
            "contribution" => live.contribution(&reference)?,
            "object" => match parse_hex_digest(&reference) {
                Some(digest) => live.object(digest, RetentionClass::Record),
                None => live
                    .problems
                    .push(format!("native gate root {reference} is malformed")),
            },
            _ => live
                .problems
                .push(format!("unknown native gate root kind {kind}")),
        }
    }
    // Fresh generations retain their own source and pending work independently
    // of the target lifetime. Preparation or an event never retires these roots.
    let generation_roots: Vec<(String, String)> = collect_live_roots(
        connection
            .prepare("SELECT kind,reference FROM local_generation_roots")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?,
        &mut live.identity_roots_remaining,
    )?;
    for (kind, reference) in generation_roots {
        match kind.as_str() {
            "snapshot" => live.snapshot(&reference)?,
            "contribution" => live.contribution(&reference)?,
            "object" => match parse_hex_digest(&reference) {
                Some(digest) => live.object(digest, RetentionClass::Record),
                None => live
                    .problems
                    .push(format!("generation root {reference} is malformed")),
            },
            _ => live
                .problems
                .push(format!("unknown generation root kind {kind}")),
        }
    }
    live.expand_identity_proofs()?;
    Ok(live)
}

pub(crate) fn live_identity_revision_roots(
    store: &CollaborationStore,
    now_ms: i64,
) -> Result<BTreeSet<RecordId>, GcError> {
    let live = live_closure_with_identity_limit(store, now_ms, Some(MAX_IDENTITY_REVISIONS))?;
    if !live.problems.is_empty() {
        return Err(GcError::Blocked(
            live.problems
                .into_iter()
                .map(|detail| GcBlocker {
                    kind: "dangling_root",
                    detail,
                })
                .collect(),
        ));
    }
    Ok(live.revisions)
}
