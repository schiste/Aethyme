//! Corroboration between signals and signal counts.

use super::*;

pub(in crate::explore) fn surface_flow_relevant_for_request(
    request: &str,
    surface_flow: &SurfaceFlowExploreEvidence,
) -> bool {
    !surface_flow.entrypoints.is_empty()
        || !surface_flow.surface_paths.is_empty()
        || !surface_flow.credential_flows.is_empty()
        || contains_any_text(
            &request.to_ascii_lowercase(),
            &[
                "credential",
                "entrypoint",
                "middleware",
                "proxy",
                "route",
                "surface",
                "webhook",
                "worker",
            ],
        )
}

pub(in crate::explore) fn surface_flow_complete_for_request(
    observability: &serde_json::Value,
) -> bool {
    let missing_count = observability
        .get("missing_expected_surfaces")
        .and_then(|value| value.as_array())
        .map(Vec::len)
        .unwrap_or(0);
    matches!(
        surface_flow_status(observability),
        Some("covered") | Some("no_surface_signals")
    ) && missing_count == 0
}
