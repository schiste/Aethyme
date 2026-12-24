//! What each analysis producer reports about itself.

use super::*;

/// What selection needs from one analysis envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalysisSummary {
    pub status: Status,
    pub binding: Binding,
    /// The envelope is provably about the scope: an `explain_impact` or
    /// `find_references` result whose subject covers every scope path.
    pub scoped: bool,
    /// `(path, edge)` pairs the envelope relates to the scope.
    pub related: Vec<(Vec<u8>, String)>,
}

/// The impact result sets an `explain_impact` envelope can carry.
pub(super) const EDGE_KINDS: [&str; 8] = [
    "direct",
    "transitive",
    "callers",
    "importers",
    "tests",
    "configs",
    "manifests",
    "impacted",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProducerStatus {
    Supported,
    Unavailable,
    Incompatible,
}

impl ProducerStatus {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::Unavailable => "unavailable",
            Self::Incompatible => "incompatible",
        }
    }
}

/// Check a producer claim against the evidence available to this reader.
/// Pinned IDs are resolved through the published local view manifest; parsing
/// a syntactically valid ID is not producer evidence. Legacy support is
/// limited to the current GraphImpact adapter's version and provenance shape.
pub(super) fn producer_status(
    store: &CollaborationStore,
    envelope: &AnalysisEnvelope,
    source: Option<&SourceSnapshotId>,
) -> ProducerStatus {
    match &envelope.profile {
        ProfileRef::Pinned(profile_id) => pinned_view_status(store, envelope, source, profile_id),
        ProfileRef::Legacy(profile) => legacy_graph_impact_status(envelope, profile),
    }
}

fn pinned_view_status(
    store: &CollaborationStore,
    envelope: &AnalysisEnvelope,
    source: Option<&SourceSnapshotId>,
    profile_id: &RecordId,
) -> ProducerStatus {
    use crate::analysis_view::{VIEW_SCHEMA, ViewProfile, open_view, view_name};

    let Some(Value::Object(provenance)) = envelope.provenance.as_ref() else {
        return ProducerStatus::Unavailable;
    };
    let (
        Some(Value::String(view)),
        Some(Value::Integer(generation)),
        Some(Value::String(fragment_digest)),
        Some(Value::String(mode)),
    ) = (
        provenance.get("view"),
        provenance.get("generation"),
        provenance.get("fragment_set_sha256"),
        provenance.get("mode"),
    )
    else {
        return ProducerStatus::Unavailable;
    };
    if !safe_view_name(view) || *generation <= 0 || !lower_hex(fragment_digest, 64) {
        return ProducerStatus::Unavailable;
    }
    if mode != "fresh" {
        return ProducerStatus::Incompatible;
    }
    let Ok(reader) = open_view(store, view) else {
        return ProducerStatus::Unavailable;
    };
    let manifest = reader.manifest();
    let Ok(snapshot) = SourceSnapshotId::parse(&manifest.snapshot) else {
        return ProducerStatus::Incompatible;
    };
    let current_profile = ViewProfile::current(&manifest.profile.repo_name);
    let subject_matches = match envelope.operation {
        Operation::FindReferences => {
            matches!(&envelope.subject, Subject::Snapshot(id) if id == &snapshot)
                && envelope.base_subject.is_none()
        }
        Operation::ExplainImpact => {
            matches!(&envelope.subject, Subject::ChangedPaths(digest) if lower_hex(digest, 64))
                && matches!(
                    &envelope.base_subject,
                    Some(Subject::Snapshot(id)) if id == &snapshot
                )
        }
        Operation::ResolveSymbol | Operation::DescribeChange => false,
    };
    let source_matches = source.is_some_and(|source| source == &snapshot);
    let pinned_id_matches = manifest.profile.reference() == ProfileRef::Pinned(profile_id.clone());
    let manifest_is_ready = manifest.safe_to_use && manifest.coverage_mode == "complete";
    let manifest_state_matches = match manifest.state {
        crate::analysis_view::ViewState::Ready => manifest_is_ready,
        crate::analysis_view::ViewState::Partial => !manifest_is_ready,
    };
    if manifest.schema != VIEW_SCHEMA
        || manifest.profile_digest != manifest.profile.digest()
        || manifest.profile != current_profile
        || manifest.generation != *generation as u64
        || manifest.view != *view
        || view_name(&snapshot, &manifest.profile) != *view
        || manifest.fragment_set_sha256 != *fragment_digest
        || !lower_hex(&manifest.fragment_set_sha256, 64)
        || !source_matches
        || !subject_matches
        || !manifest_state_matches
        || (manifest.state == crate::analysis_view::ViewState::Partial
            && envelope.coverage == Coverage::CompleteWithinProfile)
    {
        return ProducerStatus::Incompatible;
    }
    if !pinned_id_matches {
        return ProducerStatus::Incompatible;
    }
    ProducerStatus::Supported
}
