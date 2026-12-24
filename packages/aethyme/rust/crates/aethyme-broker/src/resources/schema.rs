//! The tables of the host resource store.

use super::*;

pub(super) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL);
INSERT OR IGNORE INTO meta VALUES ('schema_version', 1);
INSERT OR IGNORE INTO meta VALUES ('generation', 0);

CREATE TABLE IF NOT EXISTS resource_leases (
 lease_id TEXT PRIMARY KEY,
 request_id TEXT NOT NULL UNIQUE,
 request_digest TEXT NOT NULL,
 repository TEXT NOT NULL,
 worktree_fingerprint TEXT NOT NULL,
 run_id TEXT NOT NULL,
 generation INTEGER NOT NULL UNIQUE,
 ownership_token TEXT NOT NULL,
 state TEXT NOT NULL CHECK (state IN ('active','quarantined','released')),
 holder_pid INTEGER,
 created_at INTEGER NOT NULL,
 expires_at INTEGER NOT NULL,
 updated_at INTEGER NOT NULL,
 released_at INTEGER
);
CREATE TABLE IF NOT EXISTS resource_allocations (
 lease_id TEXT NOT NULL REFERENCES resource_leases(lease_id),
 resource_key TEXT NOT NULL,
 kind TEXT NOT NULL CHECK (kind IN ('namespace','tcp_port','capacity','exclusive_key')),
 value TEXT NOT NULL,
 units INTEGER,
 capacity_limit INTEGER,
 PRIMARY KEY (lease_id, resource_key)
);
CREATE INDEX IF NOT EXISTS resource_leases_by_state ON resource_leases(state, expires_at);
CREATE INDEX IF NOT EXISTS resource_allocations_by_value
 ON resource_allocations(kind, value, lease_id);
CREATE TABLE IF NOT EXISTS resource_reap_observations (
 lease_id TEXT PRIMARY KEY REFERENCES resource_leases(lease_id),
 generation INTEGER NOT NULL,
 reaped_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS managed_storage_meta (
 key TEXT PRIMARY KEY,
 value INTEGER NOT NULL
);
INSERT OR IGNORE INTO managed_storage_meta VALUES ('schema_version', 1);
CREATE TABLE IF NOT EXISTS managed_storage_policies (
 repository TEXT NOT NULL,
 filesystem_id TEXT NOT NULL,
 managed_cap_bytes INTEGER NOT NULL CHECK (managed_cap_bytes >= 0),
 free_reserve_bytes INTEGER NOT NULL CHECK (free_reserve_bytes >= 0),
 policy_digest TEXT NOT NULL,
 updated_at INTEGER NOT NULL,
 PRIMARY KEY (repository, filesystem_id)
);
CREATE TABLE IF NOT EXISTS managed_storage_claims (
 repository TEXT NOT NULL,
 filesystem_id TEXT NOT NULL,
 claim_id TEXT NOT NULL,
 request_digest TEXT NOT NULL,
 policy_digest TEXT NOT NULL,
 policy_cap_bytes INTEGER NOT NULL CHECK (policy_cap_bytes >= 0),
 policy_free_reserve_bytes INTEGER NOT NULL CHECK (policy_free_reserve_bytes >= 0),
 materialization TEXT NOT NULL,
 root_identity TEXT NOT NULL,
 state TEXT NOT NULL CHECK (state IN ('reserved','charged','uncertain','cleanup_pending','released')),
 requested_bytes INTEGER NOT NULL CHECK (requested_bytes > 0),
 reserved_bytes INTEGER NOT NULL CHECK (reserved_bytes >= 0),
 measured_bytes INTEGER CHECK (measured_bytes IS NULL OR measured_bytes >= 0),
 release_receipt_digest TEXT,
 created_at INTEGER NOT NULL,
 updated_at INTEGER NOT NULL,
 PRIMARY KEY (repository, filesystem_id, claim_id),
 CHECK (state != 'reserved' OR measured_bytes IS NULL),
 CHECK (state != 'charged' OR (reserved_bytes = 0 AND measured_bytes IS NOT NULL)),
 CHECK (state != 'cleanup_pending' OR (reserved_bytes = 0 AND measured_bytes IS NOT NULL)),
 CHECK (state != 'released' OR release_receipt_digest IS NOT NULL)
);
CREATE INDEX IF NOT EXISTS managed_storage_claims_by_filesystem_state
 ON managed_storage_claims(filesystem_id, state);

-- Additive lineage metadata keeps the shared host-resource schema at v1.
-- It records charged-root mutation epochs without changing old claim rows.
CREATE TABLE IF NOT EXISTS managed_storage_claim_lineage (
 repository TEXT NOT NULL,
 filesystem_id TEXT NOT NULL,
 claim_id TEXT NOT NULL,
 predecessor_claim_id TEXT,
 baseline_bytes INTEGER NOT NULL CHECK (baseline_bytes >= 0),
 root_instance_id TEXT,
 superseded_by_claim_id TEXT,
 updated_at INTEGER NOT NULL,
 PRIMARY KEY (repository, filesystem_id, claim_id),
 UNIQUE (repository, filesystem_id, predecessor_claim_id),
 UNIQUE (repository, filesystem_id, superseded_by_claim_id),
 CHECK (predecessor_claim_id IS NULL OR predecessor_claim_id != claim_id),
 CHECK (superseded_by_claim_id IS NULL OR superseded_by_claim_id != claim_id),
 FOREIGN KEY (repository,filesystem_id,claim_id)
   REFERENCES managed_storage_claims(repository,filesystem_id,claim_id),
 FOREIGN KEY (repository,filesystem_id,predecessor_claim_id)
   REFERENCES managed_storage_claims(repository,filesystem_id,claim_id),
 FOREIGN KEY (repository,filesystem_id,superseded_by_claim_id)
   REFERENCES managed_storage_claims(repository,filesystem_id,claim_id)
);
CREATE INDEX IF NOT EXISTS managed_storage_lineage_by_predecessor
 ON managed_storage_claim_lineage(repository,filesystem_id,predecessor_claim_id);

"#;

// The capacity sums start from live leases (`CROSS JOIN` fixes that order):
// released leases are kept, and summing a busy pool's whole history took
// seconds under the write lock.
pub(super) const SUPERVISED_HOLD_MIGRATION: &str = r#"
CREATE TABLE resource_supervised_capacity_holds (
 lease_id TEXT NOT NULL REFERENCES resource_leases(lease_id),
 generation INTEGER NOT NULL,
 created_at INTEGER NOT NULL,
 PRIMARY KEY (lease_id, generation)
);

CREATE TRIGGER resource_supervised_hold_capacity_insert
BEFORE INSERT ON resource_allocations
WHEN NEW.kind='capacity'
 AND EXISTS (
     SELECT 1
     FROM resource_supervised_capacity_holds h
     JOIN resource_leases hl ON hl.lease_id=h.lease_id AND hl.generation=h.generation
     JOIN resource_allocations held ON held.lease_id=h.lease_id
          AND held.kind='capacity' AND held.value=NEW.value
     WHERE hl.state IN ('active','quarantined')
 )
 AND COALESCE((
     SELECT SUM(COALESCE(a.units,0))
     FROM resource_leases l
     CROSS JOIN resource_allocations a ON a.lease_id=l.lease_id
     WHERE a.kind='capacity' AND a.value=NEW.value
       AND l.state IN ('active','quarantined')
 ),0) + COALESCE(NEW.units,0) > MIN(
     COALESCE(NEW.capacity_limit,0),
     COALESCE((
         SELECT MIN(a.capacity_limit)
         FROM resource_leases l
         CROSS JOIN resource_allocations a ON a.lease_id=l.lease_id
         WHERE a.kind='capacity' AND a.value=NEW.value
           AND l.state IN ('active','quarantined')
     ),COALESCE(NEW.capacity_limit,0))
 )
BEGIN
 SELECT RAISE(ABORT, 'supervised capacity hold exceeds pool limit');
END;

CREATE TRIGGER resource_supervised_hold_capacity_delete
BEFORE DELETE ON resource_allocations
WHEN EXISTS (
 SELECT 1 FROM resource_supervised_capacity_holds h
 JOIN resource_leases l ON l.lease_id=h.lease_id AND l.generation=h.generation
 WHERE h.lease_id=OLD.lease_id
)
BEGIN
 SELECT RAISE(ABORT, 'supervised capacity hold requires verified release or reconciliation');
END;

CREATE TRIGGER resource_supervised_hold_capacity_update
BEFORE UPDATE ON resource_allocations
WHEN EXISTS (
 SELECT 1 FROM resource_supervised_capacity_holds h
 JOIN resource_leases l ON l.lease_id=h.lease_id AND l.generation=h.generation
 WHERE h.lease_id IN (OLD.lease_id,NEW.lease_id)
)
BEGIN
 SELECT RAISE(ABORT, 'supervised capacity hold requires verified release or reconciliation');
END;

CREATE TRIGGER resource_supervised_hold_lease_release
BEFORE UPDATE OF state ON resource_leases
WHEN NEW.state='released' AND OLD.state!='released'
 AND EXISTS (
     SELECT 1 FROM resource_supervised_capacity_holds h
     WHERE h.lease_id=OLD.lease_id AND h.generation=OLD.generation
 )
BEGIN
 SELECT RAISE(ABORT, 'supervised capacity hold requires verified release or reconciliation');
END;

CREATE TRIGGER resource_supervised_hold_lease_delete
BEFORE DELETE ON resource_leases
WHEN EXISTS (
 SELECT 1 FROM resource_supervised_capacity_holds h
 WHERE h.lease_id=OLD.lease_id AND h.generation=OLD.generation
)
BEGIN
 SELECT RAISE(ABORT, 'supervised capacity hold requires verified release or reconciliation');
END;
"#;
