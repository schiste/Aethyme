//! Namespace conflicts between independent proposals.

use super::*;

/// Refuse two independent proposals that create the same path, even when the
/// bytes match. Existing base paths remain for the composer to reconcile.
pub fn validate_file_proposals(
    proposals: &[FileIdentityTransition],
) -> Result<(), FileNamespaceConflict> {
    let Some(first) = proposals.first() else {
        return Ok(());
    };
    let mut proposal_ids = BTreeSet::new();
    let mut by_path: BTreeMap<Vec<u8>, BTreeSet<String>> = BTreeMap::new();
    for proposal in proposals {
        if proposal.project_id != first.project_id || proposal.base != first.base {
            return Err(FileNamespaceConflict {
                path: Vec::new(),
                proposal_ids: vec![first.proposal_id.clone(), proposal.proposal_id.clone()],
                kind: FileNamespaceConflictKind::IncompatibleNamespace,
            });
        }
        if !proposal_ids.insert(proposal.proposal_id.clone()) {
            return Err(FileNamespaceConflict {
                path: Vec::new(),
                proposal_ids: vec![proposal.proposal_id.clone()],
                kind: FileNamespaceConflictKind::DuplicateProposal,
            });
        }
        for change in &proposal.changes {
            let Some(after) = change.after.as_ref() else {
                continue;
            };
            let destination_is_new = match change.relation {
                IdentityRelation::ExplicitRename => change
                    .before
                    .as_ref()
                    .is_some_and(|before| before.path != after.path),
                IdentityRelation::New
                | IdentityRelation::UncertainRename
                | IdentityRelation::ExplicitCopy
                | IdentityRelation::ExplicitSplit => change.before.is_none(),
                _ => false,
            };
            if destination_is_new {
                by_path
                    .entry(after.path.clone())
                    .or_default()
                    .insert(proposal.proposal_id.clone());
            }
        }
    }
    if let Some((path, proposal_ids)) = by_path.into_iter().find(|(_, ids)| ids.len() > 1) {
        return Err(FileNamespaceConflict {
            path,
            proposal_ids: proposal_ids.into_iter().collect(),
            kind: FileNamespaceConflictKind::CompetingPath,
        });
    }
    Ok(())
}
