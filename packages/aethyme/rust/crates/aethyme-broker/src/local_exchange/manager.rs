//! Durable Local consumer of the explicit trusted native peer interface.

use super::*;
use crate::collaboration_archive::{self as archive, ObjectDigest};
use crate::collaboration_gc::{self as gc, ArchiveUse};
use crate::collaboration_state::CollaborationStore;
use crate::file_lock::{ExclusiveFileLock, open_lock_file};
use crate::local_authority::{self as authority, Epoch, Guard};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use std::time::{SystemTime, UNIX_EPOCH};

mod appointment;
mod current_peer;
mod delivery;
mod events;
mod identity;
mod ingress;
mod locking;
mod polling;
mod project_binding;
mod proofs;
#[cfg(test)]
mod revision_tests;
mod revocation;

pub use appointment::AppointedPeer;
pub use appointment::appoint;
use current_peer::CurrentPeer;
use current_peer::current;
pub use delivery::Delivery;
pub use delivery::deliver;
use delivery::reserve_observation;
use events::cursor_row;
use events::project;
use events::require_stream;
use events::save_event;
use identity::now;
use identity::operator_guard;
pub(super) use identity::scope_id;
use identity::stream_id;
pub use ingress::enqueue;
pub use ingress::stage_capture_metadata;
use ingress::validate_capture_envelope;
use locking::paths_within_peer_scope;
use locking::peer_lock;
use locking::pin;
#[cfg(test)]
use polling::add_snapshot_recovery_bytes;
pub use polling::poll;
pub use polling::projection;
pub use polling::recover_snapshot;
use project_binding::validate_revision_project_binding;
use proofs::VerifiedRevisionRetention;
use proofs::event_from;
use proofs::packet_from;
use proofs::retain_revision_proof;
use revocation::clear_projection;
pub use revocation::disable;
use revocation::is_revocation;
use revocation::revoke;

const MAX_BINDINGS: i64 = 64;

const MAX_HISTORY_EVENTS: i64 = 4096;

const MAX_OBSERVATION_OPERATIONS: i64 = 1024;

const MAX_REVISION_PROOF_OBJECTS: usize = 128;

const MAX_REVISION_PROOF_BYTES: usize = MAX_SNAPSHOT_RECOVERY_BYTES;

const MAX_REVISION_PROOF_SNAPSHOTS: usize = MAX_REVISION_PROOF_OBJECTS * 2;

const MAX_SNAPSHOT_RECOVERY_PROOF_OBJECTS: usize = 1024;

const MAX_SNAPSHOT_RECOVERY_PROOF_SNAPSHOTS: usize = MAX_SNAPSHOT_RECOVERY_PROOF_OBJECTS * 2;

const KIND: &str = "exchange_metadata_v0";

static BINDING: RecordSchema = RecordSchema {
    name: "aethyme.exchange-binding/provisional-v0",
    fields: &[FieldSpec {
        name: "spec",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

static SCOPE: RecordSchema = RecordSchema {
    name: "aethyme.exchange-scope/provisional-v0",
    fields: &[FieldSpec {
        name: "spec",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

static STREAM: RecordSchema = RecordSchema {
    name: "aethyme.exchange-stream/provisional-v0",
    fields: &[FieldSpec {
        name: "spec",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

#[derive(Serialize)]
struct BindingBody<'a> {
    epoch: &'a str,
    peer: &'a PeerSpec,
}

#[cfg(test)]
mod revision_snapshot_budget_tests {
    use super::*;

    #[test]
    fn snapshot_recovery_rejects_aggregate_over_budget_before_append() {
        assert_eq!(
            add_snapshot_recovery_bytes(MAX_SNAPSHOT_RECOVERY_BYTES - 1, 1).unwrap(),
            MAX_SNAPSHOT_RECOVERY_BYTES
        );
        assert!(matches!(
            add_snapshot_recovery_bytes(MAX_SNAPSHOT_RECOVERY_BYTES - 1, 2),
            Err(ExchangeError::Limit)
        ));
    }
}
