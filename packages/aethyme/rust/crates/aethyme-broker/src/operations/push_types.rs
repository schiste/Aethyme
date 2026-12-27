//! Post-merge cleanup and push planning.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PostMergeCleanupState {
    Cleaned,
    NotNeeded,
    Deferred,
}

impl PostMergeCleanupState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cleaned => "cleaned",
            Self::NotNeeded => "not_needed",
            Self::Deferred => "deferred",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PostMergeCleanupReport {
    pub state: PostMergeCleanupState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch_operation_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<crate::AutomaticIntegrationCleanupReport>,
    pub explanation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_action: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct ExactPushDestination {
    pub(super) destination_ref: String,
    pub(super) pre_push_sha: Option<String>,
    pub(super) proposed_sha: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct ExactPushPlan {
    pub(super) remote: String,
    pub(super) destinations: Vec<ExactPushDestination>,
}

/// What a successful push actually sent, per destination.
///
/// The planner already resolves this to answer "did the push send what the
/// dry run inspected"; reporting it closes the gap that let a `HEAD:` refspec
/// publish an unintended commit under a success line that named neither (#269).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PushedRef {
    pub destination_ref: String,
    pub proposed_sha: String,
}

#[derive(Debug, Clone)]
pub(super) enum PushPlanning {
    NotApplicable,
    Unsupported { reason: &'static str },
    Unavailable { reason: &'static str },
    Planned(ExactPushPlan),
}

impl PushPlanning {
    /// Whether this plan sends exactly what an earlier plan described.
    ///
    /// Compared by destination, proposed commit and the remote's old value,
    /// which is precisely what the pre-push hook was given on stdin during the
    /// dry run. A remote that moved in between gets a push the hook never
    /// judged, so it is not covered either. Anything the planner cannot
    /// describe exactly is treated as not covered, so an unplannable push never
    /// reaches the remote with its hook skipped.
    pub(super) fn matches_prechecked(&self, earlier: &PushPlanning) -> bool {
        match (self, earlier) {
            (Self::Planned(now), Self::Planned(before)) => {
                now.remote == before.remote
                    && now.destinations.len() == before.destinations.len()
                    && now.destinations.iter().zip(&before.destinations).all(
                        |(current, earlier)| {
                            current.destination_ref == earlier.destination_ref
                                && current.proposed_sha == earlier.proposed_sha
                                && current.pre_push_sha == earlier.pre_push_sha
                        },
                    )
            }
            _ => false,
        }
    }

    pub(super) fn journal_value(&self) -> Option<serde_json::Value> {
        match self {
            Self::NotApplicable => None,
            Self::Unsupported { reason } => Some(json!({
                "planning": "unsupported",
                "reason": reason,
            })),
            Self::Unavailable { reason } => Some(json!({
                "planning": "unavailable",
                "reason": reason,
            })),
            Self::Planned(plan) => Some(json!({
                "planning": "planned",
                "plan": plan,
            })),
        }
    }
}
