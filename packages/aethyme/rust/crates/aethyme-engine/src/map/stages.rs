//! Building the graph.

use super::*;

fn stage_profile(name: &str, duration_ms: u128) -> BuildStageProfile {
    BuildStageProfile {
        name: name.to_string(),
        duration_ms,
    }
}

pub(super) fn push_stage<F>(
    stages: &mut Vec<BuildStageProfile>,
    name: &str,
    duration_ms: u128,
    progress: &mut F,
) where
    F: FnMut(&BuildStageProfile),
{
    let stage = stage_profile(name, duration_ms);
    progress(&stage);
    stages.push(stage);
}

pub(super) fn push_unique(values: &mut Vec<String>, candidate: String) {
    if !values.contains(&candidate) {
        values.push(candidate);
    }
}
