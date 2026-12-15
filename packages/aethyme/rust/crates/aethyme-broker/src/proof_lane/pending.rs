//! The coalesced "prove this head next" request.
//!
//! A trigger that finds `proof-run.lock` held records one request in
//! `.aethyme/run/proof-pending.json` instead of dropping its head; the latest
//! request wins. The process holding the lock claims it when its targets are
//! done. Requests older than [`MAX_AGE_MS`] are dropped: the head is stale.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const PENDING_SCHEMA: &str = "aethyme.proof-pending/v1";
const PENDING_FILE: &str = "proof-pending.json";
/// A pending request older than this is dropped, not run.
pub const MAX_AGE_MS: i64 = 86_400_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRequest {
    pub schema: String,
    pub head: String,
    pub session: Option<i64>,
    /// UTC, `YYYY-MM-DDTHH:MM:SSZ`.
    pub requested_at: String,
}

fn path(main_root: &Path) -> PathBuf {
    main_root.join(".aethyme/run").join(PENDING_FILE)
}

/// Record `head` for `session`, replacing any earlier request. Written to a
/// temporary file and renamed, so a reader never sees half a request.
pub fn record(
    main_root: &Path,
    head: &str,
    session: Option<i64>,
    now_ms: i64,
) -> Result<(), String> {
    let request = PendingRequest {
        schema: PENDING_SCHEMA.into(),
        head: head.into(),
        session,
        requested_at: crate::audit::format_utc_ms(now_ms),
    };
    let target = path(main_root);
    let temporary = target.with_extension(format!("json.tmp{}", std::process::id()));
    let bytes = serde_json::to_vec_pretty(&request).map_err(|error| error.to_string())?;
    crate::file_lock::repository_run_directory(main_root)
        .and_then(|_| std::fs::write(&temporary, bytes))
        .and_then(|()| std::fs::rename(&temporary, &target))
        .map_err(|error| format!("cannot record the pending proof request: {error}"))
}

/// Claim the pending request, if one should still run: it is removed either
/// way. A request for `ran_head` (already proven), an unreadable one and one
/// older than [`MAX_AGE_MS`] are dropped and answer `None`. Call under the
/// run lock.
pub fn claim(main_root: &Path, ran_head: &str, now_ms: i64) -> Option<PendingRequest> {
    let _span = crate::phase_telemetry::span("proof_pending_claim");
    let target = path(main_root);
    let bytes = std::fs::read(&target).ok()?;
    crate::warn_unrecorded(
        "remove the claimed proof request",
        std::fs::remove_file(&target),
    );
    let request: PendingRequest = serde_json::from_slice(&bytes).ok()?;
    let age = now_ms - crate::audit::parse_utc_ms(&request.requested_at).unwrap_or(0);
    (request.schema == PENDING_SCHEMA && request.head != ran_head && age < MAX_AGE_MS)
        .then_some(request)
}
