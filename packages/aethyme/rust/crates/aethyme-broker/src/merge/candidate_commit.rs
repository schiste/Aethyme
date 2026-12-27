//! The typed candidate commit a verification judges.

use super::*;

/// Materialize a typed candidate commit without invoking any gate or
/// verification policy. The caller supplies the replay result and provenance.
pub(super) fn mint_verification_candidate(
    repo: &GitRepo,
    base: &str,
    inputs: Vec<String>,
    tree: &str,
    message: &str,
    attribution: &crate::attribution::Attribution,
    history_parent: Option<&str>,
) -> Result<VerificationCandidate, BrokerOpError> {
    // The optional second parent is the exact, fully owned source DAG. Keep
    // the verified integration base first, and preserve broker attribution
    // and contract decisions on the newly gated commit as on linear replay.
    let parents = match history_parent {
        Some(head) => vec![base, head],
        None => vec![base],
    };
    let commit = repo.commit_tree(tree, &parents, message, attribution)?;
    Ok(VerificationCandidate {
        base: base.to_string(),
        inputs,
        tree: tree.to_string(),
        commit,
    })
}

pub(super) fn append_verification_contract(message: &mut String, pending_messages: &str) {
    if let Some(decision) = crate::contract_check::parse_contract_decision(pending_messages) {
        message.push_str("\n\nContract decision: ");
        message.push_str(decision.label());
        // The contract gate reads this commit, not the session's. Dropping
        // the justification made a justified `none` unpassable here.
        if let Some(reason) = crate::contract_check::parse_contract_justification(pending_messages)
        {
            message.push_str("\nContract justification: ");
            message.push_str(&reason);
        }
    }
}
