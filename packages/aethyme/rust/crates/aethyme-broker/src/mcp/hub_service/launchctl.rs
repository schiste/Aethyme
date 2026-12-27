use super::*;

pub(super) fn target(plan: &Plan) -> String {
    format!("gui/{}/{LABEL}", plan.uid)
}

pub(super) fn domain(plan: &Plan) -> String {
    format!("gui/{}", plan.uid)
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn loaded(plan: &Plan, run: Runner<'_>) -> Option<bool> {
    match run(&["print".to_string(), target(plan)]) {
        Ok(Observation::Success) => Some(true),
        Ok(Observation::Refused) => Some(false),
        _ => None,
    }
}
