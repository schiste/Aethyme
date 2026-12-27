//! Append-only ingress for a previously retained contribution with bounded
//! pending work, owner-tick batches, and status responses. Terminal audit rows
//! are retained without automatic pruning, so total history can grow over the
//! lifetime of a project; these bounds are not a total-storage cap.
//!
//! A notice is data, not execution authority. Ingress never acquires a target
//! controller lock or makes an input available. The appointed driver's next
//! owner tick revalidates the exact capture, alias, revision and authority
//! epoch before recording an arrival for the selected revision.

use crate::collaboration_archive::{self as archive, CommitOid};
use crate::collaboration_capture::{self as capture, OperationId, RetentionBoundary};
use crate::collaboration_state::CollaborationStore;
use crate::file_lock::{ExclusiveFileLock, open_lock_file};
use crate::local_target::{self as target, ControllerOwner, TargetRevision};
use aethyme_contracts::experimental_v0::{FieldKind, FieldSpec, Record, RecordId, RecordSchema};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

mod consumption;
mod ingestion;
mod records;
#[cfg(test)]
#[path = "local_capture_notice/tests.rs"]
mod tests;

pub(crate) use consumption::admit_for_owner;
pub use consumption::list_for_target;
pub use ingestion::ingest;
use ingestion::validate_capture;
use records::decode_notice;
use records::ingress_lock;
use records::now_ms;
use records::record;

const MAX_PENDING_NOTICES: i64 = 512;

const MAX_OWNER_TICK_NOTICES: i64 = 512;

const NOTICE_SCHEMA: RecordSchema = RecordSchema {
    name: "aethyme.local-capture-notice/experimental-v0",
    fields: &[FieldSpec {
        name: "notice",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeReceipt {
    pub id: RecordId,
    pub status: String,
    pub received_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NoticeStatus {
    pub id: String,
    pub operation: String,
    pub target: String,
    pub revision: String,
    pub alias: String,
    pub lineage: String,
    pub status: String,
    pub detail: Option<String>,
    pub received_ms: i64,
    pub changed_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ConsumeReport {
    pub examined: usize,
    pub available: usize,
    pub stale: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum NoticeError {
    #[error("capture notice is invalid: {0}")]
    Invalid(String),
    #[error("capture notice does not match the current selected revision or retained input")]
    Stale,
    #[error("capture notice pending limit is full")]
    Full,
    #[error("capture notice idempotency key conflicts with an existing notice")]
    Conflict,
    #[error(transparent)]
    Authority(#[from] crate::local_authority::AuthorityError),
    #[error(transparent)]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
    #[error(transparent)]
    Capture(#[from] capture::CaptureError),
    #[error(transparent)]
    Archive(#[from] archive::ArchiveError),
    #[error(transparent)]
    Target(#[from] target::TargetError),
    #[error(transparent)]
    Wave(#[from] crate::local_wave::WaveError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoticeBody {
    target: String,
    issuer: String,
    revision: String,
    alias: String,
    operation: String,
    lineage: String,
    receipt: String,
    authority_epoch: String,
    base_snapshot: String,
    base_commit: String,
    result_snapshot: String,
    result_commit: String,
    received_ms: i64,
}

#[cfg(test)]
thread_local! {
    static OWNER_TICK_HOOK: std::cell::RefCell<Option<(std::sync::mpsc::SyncSender<()>, std::sync::mpsc::Receiver<()>)>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct OwnerTickProbe;

#[cfg(test)]
impl Drop for OwnerTickProbe {
    fn drop(&mut self) {
        OWNER_TICK_HOOK.with(|hook| *hook.borrow_mut() = None);
    }
}

#[cfg(test)]
pub(crate) fn observe_owner_tick(
    reached: std::sync::mpsc::SyncSender<()>,
    resume: std::sync::mpsc::Receiver<()>,
) -> OwnerTickProbe {
    OWNER_TICK_HOOK.with(|hook| *hook.borrow_mut() = Some((reached, resume)));
    OwnerTickProbe
}

#[cfg(test)]
fn owner_tick_hook() {
    OWNER_TICK_HOOK.with(|hook| {
        if let Some((reached, resume)) = hook.borrow_mut().take() {
            let _ = reached.send(());
            let _ = resume.recv_timeout(std::time::Duration::from_secs(5));
        }
    });
}

#[cfg(not(test))]
fn owner_tick_hook() {}
