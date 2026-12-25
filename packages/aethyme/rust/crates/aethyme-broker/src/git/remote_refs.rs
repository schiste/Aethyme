//! Asking a remote what its refs point at.

use super::*;

mod default_branch;
mod exact_endpoint;
mod fetch_queries;
mod observation;
mod observe;
mod push_queries;

pub use default_branch::RemoteDefaultBranch;
use exact_endpoint::exact_push_endpoint_output;
pub(crate) use observation::RemoteRefObservation;
pub(super) use observation::{AdvisoryLine, PUSH_EVIDENCE_REMOTE, advisory_line};
