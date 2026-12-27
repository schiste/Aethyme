//! Experimental, explicit association between two independently bound Local
//! projects. The invoking project is the only side whose store is written.

use super::project::{committed_enrollment, committed_regular_file, is_ancestor};
use super::{Failure, Output};
use crate::collaboration_archive::{self as archive, CommitOid, ObjectDigest};
use crate::collaboration_gc::{self, ArchiveUse};
use crate::collaboration_identity_store::{self as identity_store, ApprovedProjectBinding};
use crate::collaboration_sensitive::{self, ResponseUse};
use crate::collaboration_state::{
    CollaborationStore, ProjectKey, inspect_store_for_repository, locate_for_repository,
    open_for_repository,
};
use aethyme_contracts::experimental_v0::project_association::{
    MAX_PROJECT_ASSOCIATION_BYTES, PROJECT_ASSOCIATION_PATH, ProjectAssociationDescriptor,
    ProjectAssociationNonce,
};
use aethyme_contracts::experimental_v0::project_identity::{
    PROJECT_DESCRIPTOR_PATH, ProjectDescriptor,
};
use aethyme_contracts::experimental_v0::{RecordId, SourceSnapshot};
use rusqlite::OptionalExtension;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

mod commands;
mod context;
mod errors;
mod flags;
mod load;
mod persist;
mod proposal;

pub(super) use commands::command;
pub(crate) use context::ProjectContext;
use context::association_descriptor;
pub(crate) use context::inspect_project;
use context::validate_binding_matches_context;
use errors::identity_binding_failure;
use errors::sqlite;
use flags::now_ms;
use flags::parse_confirm_flags;
use flags::parse_peer_flags;
pub(crate) use flags::repository_roots;
use load::load_association_row;
use persist::persist_confirmed_association;
use persist::read_working_association;
use persist::write_association_descriptor;
use proposal::StoredAssociation;
use proposal::new_proposal_nonce;
use proposal::persisted_revocation_matches_local_project;
use proposal::validate_association_sides;

const MAX_POLICY_BYTES: usize = 1024 * 1024;

const CONFIRM_NEXT: &str = "review the exact association RecordId, then run `aethyme collab project association confirm --peer-repo <path> --confirm <record-id>`";

const REPROPOSE_NEXT: &str = "move or remove the old `.aethyme/project-association.json`, run `aethyme collab project association propose --peer-repo <path> --write`, then review and confirm the new exact RecordId";

const ASSOCIATION_NONCE_DOMAIN: &[u8] = b"aethyme association proposal nonce v1\0";

static ASSOCIATION_PROPOSAL_SEQUENCE: AtomicU64 = AtomicU64::new(0);
