//! Checking and summarizing an analysis envelope.

use super::*;

/// Remove paths from an envelope whose producer is unknown or incompatible.
/// This remains AQ0 advisory data; it never grants authority to the analysis.
pub(super) fn checked_analysis_envelope(
    store: &CollaborationStore,
    envelope: &AnalysisEnvelope,
    source: Option<&SourceSnapshotId>,
) -> (AnalysisEnvelope, ProducerStatus) {
    let status = producer_status(store, envelope, source);
    let mut checked = envelope.clone();
    match status {
        ProducerStatus::Supported => {}
        ProducerStatus::Unavailable => {
            checked.outcome = Outcome::Unavailable;
            checked.reason = Some("analysis_profile_unavailable".into());
            checked.result = None;
        }
        ProducerStatus::Incompatible => {
            checked.outcome = Outcome::Incompatible;
            checked.reason = Some("analysis_profile_incompatible".into());
            checked.result = None;
        }
    }
    (checked, status)
}

impl AnalysisSummary {
    /// Summarize `envelope` for a reader working on `source`. Whether it is
    /// about the scope needs the store, so the caller decides `scoped`.
    pub fn of(
        envelope: &AnalysisEnvelope,
        source: Option<&SourceSnapshotId>,
        scoped: bool,
    ) -> Self {
        let snapshots: Vec<&SourceSnapshotId> =
            [Some(&envelope.subject), envelope.base_subject.as_ref()]
                .into_iter()
                .flatten()
                .filter_map(|subject| match subject {
                    Subject::Snapshot(id) => Some(id),
                    _ => None,
                })
                .collect();
        let binding = match source {
            None => Binding::Bound,
            Some(source) if snapshots.contains(&source) => Binding::Bound,
            Some(_) if snapshots.is_empty() => Binding::Unbound,
            Some(_) => Binding::OtherSource,
        };
        let mut related = Vec::new();
        if envelope.outcome == Outcome::Available
            && let Some(Value::Object(result)) = &envelope.result
        {
            for edge in EDGE_KINDS {
                if let Some(Value::Array(paths)) = result.get(edge) {
                    for path in paths {
                        if let Value::String(path) = path {
                            related.push((path.as_bytes().to_vec(), edge.to_string()));
                        }
                    }
                }
            }
        }
        Self {
            status: envelope.status(),
            binding,
            scoped,
            related,
        }
    }
}
