//! Status of the legacy graph impact producer.

use super::*;

pub(super) fn legacy_graph_impact_status(
    envelope: &AnalysisEnvelope,
    profile: &str,
) -> ProducerStatus {
    use crate::graph_impact::GraphImpactMode;

    let Some(rest) = profile.strip_prefix("aethyme-engine/") else {
        return ProducerStatus::Unavailable;
    };
    let Some((version, mode)) = rest.split_once("/graph-impact-") else {
        return ProducerStatus::Unavailable;
    };
    let Some(mode) = GraphImpactMode::parse(mode) else {
        return ProducerStatus::Unavailable;
    };
    if version != env!("CARGO_PKG_VERSION") || envelope.operation != Operation::ExplainImpact {
        return ProducerStatus::Incompatible;
    }
    let Some(Value::Object(provenance)) = envelope.provenance.as_ref() else {
        return ProducerStatus::Unavailable;
    };
    let provenance_version = provenance.get("engine_version");
    let request_digest = provenance.get("request_digest");
    let result_digest = provenance.get("result_digest");
    let (
        Some(Value::String(provenance_version)),
        Some(Value::String(request_digest)),
        Some(Value::String(result_digest)),
    ) = (provenance_version, request_digest, result_digest)
    else {
        return ProducerStatus::Unavailable;
    };
    if provenance_version != version
        || !lower_hex(request_digest, 64)
        || !lower_hex(result_digest, 64)
    {
        return ProducerStatus::Incompatible;
    }
    if !matches!(&envelope.subject, Subject::ChangedPaths(digest) if lower_hex(digest, 64)) {
        return ProducerStatus::Incompatible;
    }
    let Some(Subject::LegacyGitRevision(base_revision)) = envelope.base_subject.as_ref() else {
        return ProducerStatus::Incompatible;
    };
    if !lower_hex(base_revision, 40) && !lower_hex(base_revision, 64) {
        return ProducerStatus::Incompatible;
    }
    let Some(Value::String(graph_revision)) = provenance.get("graph_revision") else {
        return ProducerStatus::Unavailable;
    };
    if (!lower_hex(graph_revision, 40) && !lower_hex(graph_revision, 64))
        || graph_revision != base_revision
    {
        return ProducerStatus::Incompatible;
    }
    if let Some(result) = envelope.result.as_ref() {
        let Value::Object(result) = result else {
            return ProducerStatus::Incompatible;
        };
        let (active_edge, inactive_edges) = match mode {
            GraphImpactMode::Calls => ("callers", ["importers", "documents"]),
            GraphImpactMode::Imports => ("importers", ["callers", "documents"]),
            GraphImpactMode::Documents => ("documents", ["callers", "importers"]),
        };
        if !matches!(
            result.get(active_edge),
            Some(Value::Array(paths)) if paths.iter().all(|path| matches!(path, Value::String(_)))
        ) {
            return ProducerStatus::Incompatible;
        }
        for inactive_edge in inactive_edges {
            if let Some(value) = result.get(inactive_edge) {
                let Value::Array(paths) = value else {
                    return ProducerStatus::Incompatible;
                };
                if !paths.is_empty() {
                    return ProducerStatus::Incompatible;
                }
            }
        }
    }
    ProducerStatus::Supported
}

pub(super) fn safe_view_name(view: &str) -> bool {
    let Some(rest) = view.strip_prefix("view-") else {
        return false;
    };
    let Some((snapshot, profile)) = rest.split_once('-') else {
        return false;
    };
    lower_hex(snapshot, 16) && lower_hex(profile, 16)
}

pub(super) fn lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
