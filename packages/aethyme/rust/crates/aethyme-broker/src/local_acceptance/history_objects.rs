//! Objects and digests of a historical completion.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HistoricalEvidenceBody {
    pub(super) verification: String,
    pub(super) producer: String,
    pub(super) generation: String,
    pub(super) epoch: String,
    pub(super) revision: String,
    pub(super) execution: String,
    pub(super) candidate: String,
    pub(super) artifact: String,
    pub(super) output: String,
    pub(super) policy: String,
    pub(super) runtime: String,
    pub(super) image: String,
    pub(super) harness: String,
    pub(super) inventory: String,
    pub(super) profile: String,
    pub(super) result: verifier::VerificationOutcome,
    pub(super) assertions: Vec<HistoricalAssertionObservation>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HistoricalAssertionObservation {
    pub(super) id: String,
    pub(super) outcome: verifier::VerificationOutcome,
    pub(super) exit_code: Option<i32>,
    pub(super) stdout: Option<String>,
    pub(super) stderr: Option<String>,
}

pub(super) fn historical_object_digest(
    value: Option<&str>,
    kind: &'static str,
) -> Result<ObjectDigest, AcceptanceError> {
    let value = value.ok_or(AcceptanceError::MissingHistoricalObjectIdentity(kind))?;
    archive::parse_digest(value).ok_or_else(|| invalid("historical object digest"))
}

pub(super) fn inventory_object_for_execution(
    store: &CollaborationStore,
    execution: &ExecutionSnapshot,
) -> Result<ObjectDigest, AcceptanceError> {
    let harness_id =
        aethyme_contracts::experimental_v0::SourceSnapshotId::parse(&execution.spec().harness)
            .map_err(|_| invalid("historical verifier harness"))?;
    let manifest_object = ObjectDigest::of_snapshot(&harness_id);
    let manifest_bytes = archive::read_object(store, &manifest_object)?;
    let manifest = archive::parse_manifest(&manifest_bytes).ok_or(AcceptanceError::Missing)?;
    if manifest.id() != harness_id || manifest.manifest_bytes() != manifest_bytes {
        return Err(invalid("historical verifier harness manifest"));
    }
    let entry = manifest
        .entries()
        .iter()
        .find(|entry| entry.path() == b"harness/inventory.json")
        .ok_or_else(|| invalid("historical verifier inventory file"))?;
    if entry.kind() != aethyme_contracts::experimental_v0::source_snapshot::EntryKind::Regular {
        return Err(invalid("historical verifier inventory file kind"));
    }
    Ok(ObjectDigest::from_bytes(*entry.content_sha256()))
}

pub(super) fn lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn completion_rooted(
    store: &CollaborationStore,
    completion: &RecordId,
    kind: &str,
    reference: &str,
) -> Result<bool, AcceptanceError> {
    Ok(store.read_connection().query_row(
        "SELECT EXISTS(SELECT 1 FROM local_controller_completion_roots
         WHERE completion=?1 AND kind=?2 AND reference=?3)",
        params![completion.as_str(), kind, reference],
        |row| row.get(0),
    )?)
}
