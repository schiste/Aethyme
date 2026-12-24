//! The managed-storage tables and triggers.

use super::*;

/// Managed-storage migrations are additive. They never rewrite or drop legacy
/// claims, lineage, or policy rows; admission and producer state live in
/// separate tables.
pub(super) const MANAGED_STORAGE_GROUP_SCHEMA: &str = r#"
CREATE TABLE managed_storage_claim_groups (
 repository TEXT NOT NULL,
 group_id TEXT NOT NULL,
 request_id TEXT NOT NULL,
 lease_id TEXT NOT NULL,
 generation INTEGER NOT NULL CHECK (generation > 0),
 materialization TEXT NOT NULL,
 root_set_digest TEXT NOT NULL,
 pre_inventory_digest TEXT NOT NULL,
 member_manifest_digest TEXT NOT NULL,
 manifest_digest TEXT NOT NULL,
 member_count INTEGER NOT NULL CHECK (member_count BETWEEN 1 AND 32),
 state TEXT NOT NULL CHECK (state IN ('reserved','uncertain','settled')),
 receipt_digest TEXT,
 created_at INTEGER NOT NULL,
 updated_at INTEGER NOT NULL,
 PRIMARY KEY (repository, group_id),
 UNIQUE (repository, request_id),
 UNIQUE (repository, member_manifest_digest)
);
CREATE INDEX managed_storage_groups_by_request
 ON managed_storage_claim_groups(repository, request_id);
CREATE TABLE managed_storage_claim_group_members (
 repository TEXT NOT NULL,
 group_id TEXT NOT NULL,
 ordinal INTEGER NOT NULL CHECK (ordinal BETWEEN 0 AND 31),
 filesystem_id TEXT NOT NULL,
 claim_id TEXT NOT NULL,
 root_identity TEXT NOT NULL,
 claim_request_digest TEXT NOT NULL,
 requested_bytes INTEGER NOT NULL CHECK (requested_bytes > 0),
 reserved_bytes INTEGER NOT NULL CHECK (reserved_bytes > 0),
 predecessor_claim_id TEXT,
 baseline_bytes INTEGER NOT NULL CHECK (baseline_bytes >= 0),
 root_instance_id TEXT,
 PRIMARY KEY (repository, group_id, ordinal),
 UNIQUE (repository, filesystem_id, claim_id),
 UNIQUE (repository, group_id, filesystem_id, root_identity),
 FOREIGN KEY (repository, group_id)
   REFERENCES managed_storage_claim_groups(repository, group_id),
 FOREIGN KEY (repository, filesystem_id, claim_id)
   REFERENCES managed_storage_claims(repository, filesystem_id, claim_id)
);
CREATE INDEX managed_storage_group_members_by_claim
 ON managed_storage_claim_group_members(repository, filesystem_id, claim_id);
CREATE INDEX IF NOT EXISTS managed_storage_group_members_by_root
 ON managed_storage_claim_group_members(repository, filesystem_id, root_identity, group_id);
CREATE INDEX IF NOT EXISTS managed_storage_group_members_by_root_global
 ON managed_storage_claim_group_members(filesystem_id, root_identity, repository, group_id);
"#;

/// Additive managed-storage producer journal. The durable random producer id
/// and immutable group/plan digests survive restart; a process-local helper id
/// is never written here and no row in this schema grants settlement rights.
pub(super) const MANAGED_STORAGE_PRODUCER_SCHEMA: &str = r#"
CREATE TABLE managed_storage_preparation_producers (
 repository TEXT NOT NULL,
 producer_id TEXT NOT NULL CHECK (length(producer_id)=64),
 group_id TEXT NOT NULL,
 request_id TEXT NOT NULL,
 lease_id TEXT NOT NULL,
 generation INTEGER NOT NULL CHECK (generation > 0),
 materialization TEXT NOT NULL,
 root_set_digest TEXT NOT NULL,
 pre_inventory_digest TEXT NOT NULL,
 member_manifest_digest TEXT NOT NULL,
 manifest_digest TEXT NOT NULL,
 plan_digest TEXT NOT NULL,
 step_count INTEGER NOT NULL CHECK (step_count BETWEEN 1 AND 32),
 next_step_ordinal INTEGER NOT NULL CHECK (next_step_ordinal BETWEEN 0 AND 32
   AND next_step_ordinal <= step_count),
 state TEXT NOT NULL CHECK (state IN ('active','intent','steps_complete','stopped','uncertain')),
 created_at INTEGER NOT NULL,
 updated_at INTEGER NOT NULL,
 PRIMARY KEY (repository, producer_id),
 UNIQUE (producer_id),
 UNIQUE (repository, group_id),
 FOREIGN KEY (repository, group_id)
   REFERENCES managed_storage_claim_groups(repository, group_id)
);
CREATE INDEX managed_storage_preparation_producers_by_group
 ON managed_storage_preparation_producers(repository, group_id);
CREATE TABLE managed_storage_preparation_steps (
 repository TEXT NOT NULL,
 producer_id TEXT NOT NULL,
 ordinal INTEGER NOT NULL CHECK (ordinal BETWEEN 0 AND 31),
 name TEXT NOT NULL,
 step_digest TEXT NOT NULL,
 state TEXT NOT NULL CHECK (state IN ('planned','intent','terminal','cleanup_unknown')),
 intent_token TEXT UNIQUE,
 outcome_code TEXT,
 exit_code INTEGER,
 terminal_digest TEXT,
 created_at INTEGER NOT NULL,
 updated_at INTEGER NOT NULL,
 PRIMARY KEY (repository, producer_id, ordinal),
 FOREIGN KEY (repository, producer_id)
   REFERENCES managed_storage_preparation_producers(repository, producer_id),
 CHECK ((state IN ('planned','intent') AND outcome_code IS NULL AND terminal_digest IS NULL)
     OR (state='terminal' AND outcome_code IS NOT NULL AND terminal_digest IS NOT NULL)
     OR (state='cleanup_unknown' AND outcome_code='cleanup_unknown' AND terminal_digest IS NULL))
);
CREATE INDEX managed_storage_preparation_steps_by_state
 ON managed_storage_preparation_steps(repository, producer_id, state, ordinal);
"#;

/// One immutable proof row binds the Rust-verified joined plan and fresh
/// inventory to the only permitted producer-backed group transition. This is
/// created in the same IMMEDIATE transaction as claim reconciliation.
pub(super) const MANAGED_STORAGE_PREPARATION_SETTLEMENT_PROOF_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS managed_storage_preparation_settlement_proofs (
 repository TEXT NOT NULL,
 group_id TEXT NOT NULL,
 request_id TEXT NOT NULL,
 lease_id TEXT NOT NULL,
 generation INTEGER NOT NULL CHECK (generation > 0),
 materialization TEXT NOT NULL,
 root_set_digest TEXT NOT NULL,
 pre_inventory_digest TEXT NOT NULL,
 member_manifest_digest TEXT NOT NULL,
 manifest_digest TEXT NOT NULL,
 producer_id TEXT NOT NULL,
 plan_digest TEXT NOT NULL CHECK (length(plan_digest)=64),
 ordered_steps_digest TEXT NOT NULL CHECK (length(ordered_steps_digest)=64),
 inventory_digest TEXT NOT NULL CHECK (length(inventory_digest)=64),
 aggregate_digest TEXT NOT NULL CHECK (length(aggregate_digest)=64),
 created_at INTEGER NOT NULL,
 PRIMARY KEY (repository, group_id),
 UNIQUE (repository, producer_id),
 FOREIGN KEY (repository, group_id)
   REFERENCES managed_storage_claim_groups(repository, group_id),
 FOREIGN KEY (repository, producer_id)
   REFERENCES managed_storage_preparation_producers(repository, producer_id)
);
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_settlement_proof_insert
BEFORE INSERT ON managed_storage_preparation_settlement_proofs
WHEN NOT EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers p
 JOIN managed_storage_claim_groups g
   ON g.repository=p.repository AND g.group_id=p.group_id
 WHERE p.repository=NEW.repository AND p.group_id=NEW.group_id
   AND p.producer_id=NEW.producer_id
   AND p.request_id=NEW.request_id AND p.lease_id=NEW.lease_id
   AND p.generation=NEW.generation
   AND p.materialization=NEW.materialization
   AND p.root_set_digest=NEW.root_set_digest
   AND p.pre_inventory_digest=NEW.pre_inventory_digest
   AND p.member_manifest_digest=NEW.member_manifest_digest
   AND p.manifest_digest=NEW.manifest_digest
   AND p.plan_digest=NEW.plan_digest
   AND p.state='steps_complete' AND p.step_count>0
   AND p.next_step_ordinal=p.step_count
   AND g.repository=NEW.repository AND g.group_id=NEW.group_id
   AND g.request_id=NEW.request_id AND g.lease_id=NEW.lease_id
   AND g.generation=NEW.generation
   AND g.materialization=NEW.materialization
   AND g.root_set_digest=NEW.root_set_digest
   AND g.pre_inventory_digest=NEW.pre_inventory_digest
   AND g.member_manifest_digest=NEW.member_manifest_digest
   AND g.manifest_digest=NEW.manifest_digest
   AND g.state='reserved' AND g.receipt_digest IS NULL
)
BEGIN
 SELECT RAISE(ABORT, 'preparation settlement proof does not match a reserved completed producer');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_settlement_proof_update
BEFORE UPDATE ON managed_storage_preparation_settlement_proofs
BEGIN
 SELECT RAISE(ABORT, 'preparation settlement proofs are immutable');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_settlement_proof_delete
BEFORE DELETE ON managed_storage_preparation_settlement_proofs
BEGIN
 SELECT RAISE(ABORT, 'preparation settlement proofs are retained');
END;
"#;

/// Immutable first-use evidence for one exact operator-profile/root-set
/// adoption. The JSON receipt carries all per-root measured identities and is
/// retained within the existing per-repository row bound.
pub(super) const MANAGED_STORAGE_ADOPTION_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS managed_storage_adoptions (
 repository TEXT NOT NULL,
 adoption_id TEXT NOT NULL,
 profile_id TEXT NOT NULL,
 profile_digest TEXT NOT NULL CHECK (length(profile_digest)=64),
 root_set_digest TEXT NOT NULL CHECK (length(root_set_digest)=64),
 inventory_digest TEXT NOT NULL CHECK (length(inventory_digest)=64),
 receipt_json TEXT NOT NULL CHECK (length(receipt_json)<=65536),
 created_at INTEGER NOT NULL,
 PRIMARY KEY (repository, adoption_id)
);
CREATE INDEX IF NOT EXISTS managed_storage_adoptions_by_profile
 ON managed_storage_adoptions(repository, profile_id);
CREATE TRIGGER IF NOT EXISTS managed_storage_adoption_update
BEFORE UPDATE ON managed_storage_adoptions
BEGIN
 SELECT RAISE(ABORT, 'managed-storage adoption records are immutable');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_adoption_delete
BEFORE DELETE ON managed_storage_adoptions
BEGIN
 SELECT RAISE(ABORT, 'managed-storage adoption records are retained');
END;
"#;

// Replace the v3 guards only inside the explicit v3-to-v4 activation transaction, so every later v4 open is status-only.
pub(super) const MANAGED_STORAGE_PREPARATION_SETTLEMENT_TRIGGER_DROP: &str = r#"
DROP TRIGGER IF EXISTS managed_storage_preparation_claim_insert_fence;
DROP TRIGGER IF EXISTS managed_storage_preparation_claim_update_fence;
DROP TRIGGER IF EXISTS managed_storage_preparation_lineage_insert_fence;
DROP TRIGGER IF EXISTS managed_storage_preparation_lineage_update_fence;
DROP TRIGGER IF EXISTS managed_storage_preparation_group_member_insert_fence;
DROP TRIGGER IF EXISTS managed_storage_preparation_group_update_fence;
DROP TRIGGER IF EXISTS managed_storage_preparation_lease_identity_fence;
DROP TRIGGER IF EXISTS managed_storage_preparation_lease_state_fence;
DROP TRIGGER IF EXISTS managed_storage_preparation_allocation_delete_fence;
DROP TRIGGER IF EXISTS managed_storage_preparation_reaper_skip;
"#;
