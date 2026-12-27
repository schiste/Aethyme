//! Which directories an idle strip covers.

use super::*;

/// Whether `candidate`, which no step declares, may still go from a session
/// idle for the artifact max age (`past_max_age`): a Cargo target, which
/// Cargo rebuilds on the next build.
pub(crate) fn rebuilt_on_demand(
    candidate: &super::super::strip::StripCandidate,
    past_max_age: bool,
) -> bool {
    past_max_age && candidate.kind == super::super::strip::StripKind::CargoTarget
}

fn normalised_outputs(outputs: &[String]) -> Vec<String> {
    outputs
        .iter()
        .map(|output| {
            output
                .replace('\\', "/")
                .trim_start_matches("./")
                .trim_end_matches('/')
                .to_string()
        })
        .filter(|output| !output.is_empty())
        .collect()
}

/// Whether, and how, the declared step `outputs` cover `candidate` for an
/// open session (see the module documentation). `None`: not covered, kept
/// as `not_declared_output`.
pub(crate) fn idle_coverage(
    outputs: &[String],
    candidate: &super::super::strip::StripCandidate,
) -> Option<Coverage> {
    use super::super::strip::StripKind;
    let relative = candidate.relative.as_str();
    if declared_output_covers(outputs, relative) {
        return Some(Coverage::Exact);
    }
    let outputs = normalised_outputs(outputs);
    if candidate.kind == StripKind::Venv {
        let inside: Vec<&str> = outputs
            .iter()
            .filter_map(|output| output.strip_prefix(relative))
            .filter_map(|rest| rest.strip_prefix('/'))
            .collect();
        if inside.iter().any(|rest| {
            *rest == "pyvenv.cfg"
                || rest
                    .strip_prefix("bin/")
                    .or_else(|| rest.strip_prefix("Scripts/"))
                    .is_some_and(|name| name.starts_with("python"))
        }) {
            return Some(Coverage::EnvironmentRoot);
        }
        if !inside.is_empty() {
            return Some(Coverage::EnvironmentRootUnproven);
        }
    }
    if candidate.kind == StripKind::NodeModules
        && relative.contains('/')
        && outputs.iter().any(|output| output == "node_modules")
    {
        return Some(Coverage::WorkspaceMember);
    }
    None
}

/// Whether a step output covers `relative` (slash-separated, relative to
/// the checkout): it names exactly that directory, so `submit prepare`
/// rebuilds exactly what the strip removed. A directory merely inside a
/// declared output is kept: the step may rebuild only part of its output.
pub(crate) fn declared_output_covers(outputs: &[String], relative: &str) -> bool {
    outputs.iter().any(|output| {
        let output = output.replace('\\', "/");
        let output = output.trim_start_matches("./").trim_end_matches('/');
        !output.is_empty() && relative == output
    })
}
