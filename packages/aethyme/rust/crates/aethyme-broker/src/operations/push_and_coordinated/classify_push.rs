//! Classifying an observed exact push.

use super::*;

pub(super) struct ExactPushObservation {
    pub(in super::super) classification: &'static str,
    pub(in super::super) outcome: Option<&'static str>,
    pub(in super::super) destinations: Vec<serde_json::Value>,
}

pub(super) fn classify_exact_push_observation(
    plan: &ExactPushPlan,
    observed: &std::collections::BTreeMap<String, Option<String>>,
) -> ExactPushObservation {
    let mut all_pre_push = true;
    let mut all_proposed = true;
    let mut every_observation_is_expected = true;
    let destinations = plan
        .destinations
        .iter()
        .map(|destination| {
            let observed_sha = observed
                .get(&destination.destination_ref)
                .cloned()
                .flatten();
            all_pre_push &= observed_sha == destination.pre_push_sha;
            all_proposed &= observed_sha.as_deref() == Some(destination.proposed_sha.as_str());
            every_observation_is_expected &= observed_sha == destination.pre_push_sha
                || observed_sha.as_deref() == Some(destination.proposed_sha.as_str());
            json!({
                "destination_ref": destination.destination_ref,
                "pre_push_sha": destination.pre_push_sha,
                "proposed_sha": destination.proposed_sha,
                "observed_sha": observed_sha,
            })
        })
        .collect::<Vec<_>>();
    let (classification, outcome) = if all_proposed {
        ("succeeded", Some("succeeded"))
    } else if all_pre_push {
        ("failed", Some("failed"))
    } else if every_observation_is_expected {
        ("partial", None)
    } else {
        ("unknown", None)
    };
    ExactPushObservation {
        classification,
        outcome,
        destinations,
    }
}
