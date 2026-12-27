//! Names and arguments for launchd.

use super::*;

pub(super) fn state_name(state: LabelState) -> &'static str {
    match state {
        LabelState::Loaded => "loaded",
        LabelState::NotLoaded => "not_loaded",
        LabelState::Unknown => "unknown",
    }
}

pub(super) fn observation_name(observation: &Observation) -> &'static str {
    match observation {
        Observation::Success => "acknowledged",
        Observation::Refused => "refused",
        Observation::Unknown => "unknown",
    }
}

pub(super) fn bootstrap_args(plan: &Plan) -> Vec<String> {
    vec![
        "bootstrap".into(),
        format!("gui/{}", plan.uid),
        plan.unit_path.to_string_lossy().into_owned(),
    ]
}

pub(super) fn bootout_args(plan: &Plan) -> Vec<String> {
    vec!["bootout".into(), format!("gui/{}/{}", plan.uid, plan.label)]
}
