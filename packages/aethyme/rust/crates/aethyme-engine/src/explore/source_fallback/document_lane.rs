//! A lane for documents that match a request but rank below the source hints.
//!
//! Source outweighs documentation in the ranking, which is right for "where
//! is this implemented" and hides the answer when only a document holds it.
//! This lane lists the best of those documents beside the source hints and
//! changes neither their order nor their number.
use super::super::path_role::PathRole;
use super::{AnswerItem, ExploreSubsystem, ExploreSubsystemTarget};

/// Lane id, which the brief format reads to print its targets.
pub(crate) const DOCUMENT_LANE: &str = "matching_documents";
/// Documents listed.
const MAX_DOCUMENTS: usize = 3;

/// Whether the hit at `position` of the full ranking is returned: every one
/// of the first `max_hits`, then the best [`MAX_DOCUMENTS`] documents.
pub(super) fn selector(max_hits: usize) -> impl FnMut(usize, PathRole) -> bool {
    let mut left = MAX_DOCUMENTS;
    move |position, role| {
        if position < max_hits {
            return true;
        }
        let listed = role == PathRole::Docs && left > 0;
        left -= usize::from(listed);
        listed
    }
}

/// The lane for `documents`, or `None` when there are none.
pub(super) fn lane(documents: Vec<AnswerItem>) -> Option<ExploreSubsystem> {
    let targets = documents
        .into_iter()
        .map(|item| {
            let first = &item.evidence["line_refs"][0];
            let start = first["line"].as_u64().unwrap_or(1);
            let end = first["end_line"].as_u64().unwrap_or(start);
            ExploreSubsystemTarget {
                kind: "document".into(),
                target: item.target,
                path: item.path,
                reason: format!("Lines {start}-{end}: {}", item.reason),
                confidence: item.confidence,
            }
        })
        .collect::<Vec<_>>();
    Some(ExploreSubsystem {
        rank: 2,
        id: DOCUMENT_LANE.into(),
        label: "Documents that match".into(),
        role: "navigation_only".into(),
        confidence: targets.first()?.confidence,
        paths: targets
            .iter()
            .filter_map(|target| target.path.clone())
            .collect(),
        token_subsystems: vec![],
        top_verification_targets: targets,
        signals: vec!["bounded_content_search".into()],
        missing_coverage_warnings: vec![],
    })
}
