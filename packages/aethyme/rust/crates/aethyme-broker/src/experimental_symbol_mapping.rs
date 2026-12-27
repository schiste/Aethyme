//! Experimental advisory adapter for explicitly bound clone symbol mappings.
//!
//! The wire claim stays `proposed`. Only this non-serializable, in-process
//! binding token plus a closed set of canonical records can produce
//! `EstablishedWithinBinding`. That result is scoped to the exact project,
//! two clone identities, source snapshots, profile and independent origins;
//! it carries no verification, acceptance or execution authority.

use aethyme_contracts::experimental_v0::canonical_json::Value;
use aethyme_contracts::experimental_v0::symbol_identity::{
    EXPLICIT_SYMBOL_MAPPING_EVIDENCE_SCHEMA_NAME, OBSERVED_SYMBOL_REVISION_SCHEMA_NAME,
    SYMBOL_MAPPING_AUTHORITY, SYMBOL_MAPPING_CLAIM_SCHEMA_NAME, SYMBOL_ORIGIN_EVIDENCE_SCHEMA_NAME,
    SYMBOL_REF_SCHEMA_NAME, SymbolScopeKind, decode_symbol_identity_record, symbol_scope_kind,
};
use aethyme_contracts::experimental_v0::{
    ProjectId, Record, RecordId, SourceSnapshot, SourceSnapshotId, StateReading,
};
use aethyme_graph_schema::NodeId;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod associated;
mod binding_ids;
mod binding_sources;
mod captured;
mod claims;
mod compatibility;
mod established_evidence;
mod established_refs;
mod records;
mod resolve;
#[cfg(test)]
#[path = "experimental_symbol_mapping_tests.rs"]
mod tests;

#[cfg(test)]
pub(crate) use associated::resolve_associated_mapping;
use claims::claim_binding_matches_claim;
use claims::observation_matches;
use claims::symbol_matches;
use compatibility::mapping_scope_compatibility;
use compatibility::origin_matches;
use records::project_id;
use records::record_id;
use records::string_set;
use records::text;
use resolve::resolve_within_binding;

/// A local binding token that is not representable on the wire. The only
/// production constructor is the association resolver below, which reloads
/// the confirmed local row and both approved stores on every call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CloneSnapshotBinding {
    association_record_id: RecordId,
    left_project_id: ProjectId,
    right_project_id: ProjectId,
    left_clone_id: RecordId,
    right_clone_id: RecordId,
    left_source_snapshot: SourceSnapshotId,
    right_source_snapshot: SourceSnapshotId,
    profile: RecordId,
    left_repo_component: String,
    right_repo_component: String,
}

/// Locally captured identity and source for one clone in a mapping binding.
#[derive(Debug, Clone)]
struct CapturedCloneSnapshot<'a> {
    clone_id: RecordId,
    repo_component: String,
    source: &'a SourceSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BindingError {
    #[error("clone binding must name two distinct clones")]
    SameClone,
    #[error("association binding must name two distinct ProjectIds")]
    SameProject,
    #[error("repo namespace must be nonempty and contain no colon")]
    InvalidRepoComponent,
}

/// A positive result exists only in process and only within one exact binding.
/// It is not an assertion of universal symbol identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EstablishedWithinBinding {
    binding_record: RecordId,
    left_symbol_ref: RecordId,
    right_symbol_ref: RecordId,
    left_observation: RecordId,
    right_observation: RecordId,
    left_origin: RecordId,
    right_origin: RecordId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MappingResolution {
    EstablishedWithinBinding(EstablishedWithinBinding),
    Unknown(&'static str),
}

fn repo_component(repository: &Path) -> Option<String> {
    let component = repository.file_name()?.to_str()?;
    if component.is_empty() || component.contains(':') {
        return None;
    }
    Some(component.to_owned())
}
