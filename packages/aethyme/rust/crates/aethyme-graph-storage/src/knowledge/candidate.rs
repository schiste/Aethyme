use super::*;

/// Check a proposed change against K5 without publishing or exposing a mutable snapshot.
pub fn check_candidate(
    base: &Snapshot,
    request: &Request,
    context: &policy::Context,
) -> Result<policy::Report> {
    if request.expected_revision != base.revision || request.changes.is_empty() {
        return Err("revision mismatch".into());
    }
    let mut next = base.clone();
    for change in &request.changes {
        next.apply(change)?;
    }
    Ok(policy::evaluate(base, &next, context))
}
