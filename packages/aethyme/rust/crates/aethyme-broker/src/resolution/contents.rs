//! Comparing contributions for a kept side.

use super::*;

/// Content by entry, read once, for comparisons that ignore whitespace and
/// line endings.
pub(super) struct Contents<'a> {
    pub(super) store: &'a CollaborationStore,
    pub(super) blobs: &'a HashMap<[u8; 32], Vec<u8>>,
    pub(super) manifests: HashMap<SourceSnapshotId, Entries>,
}

impl Contents<'_> {
    pub(super) fn entries(&mut self, id: &SourceSnapshotId) -> Result<&Entries, ResolutionError> {
        if !self.manifests.contains_key(id) {
            let entries = composer::snapshot_entries(self.store, id)?;
            self.manifests.insert(id.clone(), entries);
        }
        Ok(&self.manifests[id])
    }

    /// The entry, normalized: its kind and its bytes with trailing
    /// whitespace dropped from every line, CRLF read as LF, and trailing
    /// blank lines ignored. Binary content is compared exactly.
    fn normalized(
        &self,
        entry: Option<Entry>,
    ) -> Result<Option<(EntryKind, Vec<u8>)>, ResolutionError> {
        let Some((kind, digest)) = entry else {
            return Ok(None);
        };
        let bytes = match self.blobs.get(&digest) {
            Some(bytes) => bytes.clone(),
            None => composer::blob(self.store, &digest)?,
        };
        if bytes.iter().take(8000).any(|b| *b == 0) {
            return Ok(Some((kind, bytes)));
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut lines: Vec<&str> = text
            .split('\n')
            .map(|line| line.trim_end_matches(['\r', ' ', '\t']))
            .collect();
        while lines.last().is_some_and(|line| line.is_empty()) {
            lines.pop();
        }
        Ok(Some((kind, lines.join("\n").into_bytes())))
    }

    pub(super) fn same(&self, a: Option<Entry>, b: Option<Entry>) -> Result<bool, ResolutionError> {
        if a == b {
            return Ok(true);
        }
        Ok(self.normalized(a)? == self.normalized(b)?)
    }
}

/// For a conflict with no authorized preference, a proposal that leaves a
/// conflicting path as one side had it, up to whitespace and line endings,
/// drops the other side's change: a last writer, not a resolution.
pub(super) fn keeps_one_side(
    contents: &mut Contents<'_>,
    request: &ResolutionRequest,
    accumulator: &Entries,
    candidate: &Entries,
) -> Result<Option<String>, ResolutionError> {
    let Trigger::Conflict(conflicts) = &request.trigger else {
        return Ok(None);
    };
    let preferred = |id: &str| {
        request
            .preference
            .as_ref()
            .is_some_and(|preference| preference.prefer == id)
    };
    for conflict in conflicts {
        let Some(member) = request
            .members
            .iter()
            .find(|m| m.result_commit == conflict.input)
        else {
            continue;
        };
        let path = conflict.path.as_bytes();
        let proposed = candidate.get(path).copied();
        let ours = accumulator.get(path).copied();
        let theirs = contents.entries(&member.result)?.get(path).copied();
        let is_theirs = contents.same(proposed, theirs)?;
        let is_ours = contents.same(proposed, ours)?;
        if is_theirs && !is_ours && !preferred(&member.id) {
            return Ok(Some(format!(
                "{} keeps only {}'s version: no authorized preference chooses it",
                conflict.path, member.id
            )));
        }
        let earlier_preferred = request
            .members
            .iter()
            .any(|m| m.id != member.id && preferred(&m.id));
        if is_ours && !is_theirs && !earlier_preferred {
            return Ok(Some(format!(
                "{} drops {}'s change: no authorized preference chooses the other side",
                conflict.path, member.id
            )));
        }
    }
    Ok(None)
}
