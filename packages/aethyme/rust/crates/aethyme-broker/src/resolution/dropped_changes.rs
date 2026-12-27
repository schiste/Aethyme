//! Refusing a proposal that drops a change.

use super::*;

/// A proposal may rewrite a contribution's change, but not remove it: on
/// any path a member or an accumulated contribution changed, outside the
/// conflicting paths themselves, the candidate must not be back at that
/// contribution's base where the change was present.
pub(super) fn drops_a_change(
    contents: &mut Contents<'_>,
    request: &ResolutionRequest,
    accumulator: &Entries,
    candidate: &Entries,
) -> Result<Option<String>, ResolutionError> {
    let conflicting: BTreeSet<&str> = match &request.trigger {
        Trigger::Conflict(conflicts) => conflicts.iter().map(|c| c.path.as_str()).collect(),
        Trigger::FailedChecks { .. } => BTreeSet::new(),
    };
    let mut seen = BTreeSet::new();
    for member in request.contents.iter().chain(&request.members) {
        if !seen.insert(member.lineage.clone()) {
            continue;
        }
        let accumulated = request.contents.iter().any(|m| m.lineage == member.lineage);
        let base = contents.entries(&member.base)?.clone();
        let result = contents.entries(&member.result)?.clone();
        let paths: BTreeSet<&Vec<u8>> = base
            .keys()
            .chain(result.keys())
            .filter(|path| base.get(*path) != result.get(*path))
            .collect();
        for path in paths {
            let shown = String::from_utf8_lossy(path);
            if conflicting.contains(shown.as_ref()) {
                continue;
            }
            let before = base.get(path).copied();
            if contents.same(result.get(path).copied(), before)? {
                continue;
            }
            // Present before the proposal: in the accumulator for what it
            // holds; owed by the proposal for a member not yet applied.
            let present = !accumulated || !contents.same(accumulator.get(path).copied(), before)?;
            if present && contents.same(candidate.get(path).copied(), before)? {
                return Ok(Some(format!(
                    "{shown} drops {}'s change: the candidate has its base version",
                    member.id
                )));
            }
        }
    }
    Ok(None)
}
