//! What a synthesized group was made from.

use super::*;

/// Exact lineage and candidate provenance carried into each synthesized
/// native-gate Spec. These are source bindings only and confer no trust.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SynthesizedGroupInput {
    pub id: String,
    pub lineage: String,
    pub base_snapshot: String,
    pub result_snapshot: String,
    pub base_commit: String,
    pub result_commit: String,
}

/// Versioned binding from a Local wave to one strict async-ledger result.
/// The resolver's group is still unverified; native gates must run against
/// this exact candidate before it can advance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SynthesizedGroupProvenance {
    pub schema: String,
    pub version: u32,
    pub trust: String,
    pub request_record_id: String,
    pub request_object: String,
    pub group_record_id: String,
    pub group_object: String,
    pub input_manifest_sha256: String,
    pub baseline_snapshot: String,
    pub baseline_commit: String,
    pub candidate_subject: String,
    pub candidate_tree: String,
    pub candidate_commit: String,
    pub inputs: Vec<SynthesizedGroupInput>,
}

pub(super) const SYNTHESIZED_GROUP_PROVENANCE_SCHEMA: &str =
    "aethyme.synthesized-group-provenance/experimental-v1";
