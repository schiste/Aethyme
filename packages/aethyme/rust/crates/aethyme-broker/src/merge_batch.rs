//! Verify an explicitly ready group of independent published branches against
//! one fetched base. A candidate is an object, with no queue or ref update.

use super::*;
pub use queue::Receipt as QueuedBatchReceipt;

#[path = "merge_batch/admission.rs"]
mod admission;
#[path = "merge_batch/in_slot.rs"]
mod in_slot;
#[path = "merge_batch_queue.rs"]
mod queue;
#[path = "merge_batch/report.rs"]
mod report;
#[path = "merge_batch/request.rs"]
mod request;
#[path = "merge_batch/verify.rs"]
mod verify;

use report::batch_refusal;
use request::object_id;

const MAX_BATCH_MEMBERS: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BatchMember {
    pub session_id: i64,
    pub head: String,
}

pub(crate) struct BatchRequest {
    base: String,
    members: Vec<BatchMember>,
}

#[derive(serde::Serialize)]
pub(crate) struct BatchVerification {
    pub(crate) state: &'static str,
    base: String,
    members: Vec<BatchMember>,
    candidate: Option<String>,
    tree: Option<String>,
    conflicting_session: Option<i64>,
    conflict_paths: Vec<String>,
    graph_advice: Option<String>,
    gates: Vec<GateRunOutcome>,
}

struct QueuedBatchExecution<'a> {
    /// The leader's pooled slot. Its gates may give it back while they wait
    /// for admission, so it is `None` afterwards when they did not get one
    /// again.
    slot: &'a mut Option<crate::verification::ExactTreeVerificationSlot>,
    verifier: i64,
    progress: Option<&'a crate::submit_progress::SubmitProgress>,
}

pub(super) enum QueuedAdmission {
    Single(crate::verification::ExactTreeVerificationSlot),
    Verified(QueuedBatchReceipt),
}
