//! The trigger template that fences unresolved producers.

use super::*;

/// SQLite triggers make producer-linked root and lease fences effective for
/// older already-open writers. Reapply these idempotently when opening an
/// existing schema-v3 ledger so an earlier unreleased v3 build stays fenced.
pub(super) const MANAGED_STORAGE_PRODUCER_FENCE_SCHEMA_TEMPLATE: &str = r#"
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_producer_identity_immutable
BEFORE UPDATE OF repository,producer_id,group_id,request_id,lease_id,generation,
 materialization,root_set_digest,pre_inventory_digest,member_manifest_digest,
 manifest_digest,plan_digest,step_count
ON managed_storage_preparation_producers
BEGIN
 SELECT RAISE(ABORT, 'preparation producer identity is immutable');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_producer_state_order
BEFORE UPDATE OF state,next_step_ordinal ON managed_storage_preparation_producers
WHEN NOT (
 (OLD.state='active' AND NEW.state='intent'
   AND NEW.next_step_ordinal=OLD.next_step_ordinal)
 OR (OLD.state='intent' AND NEW.state IN ('active','steps_complete','stopped')
   AND NEW.next_step_ordinal=OLD.next_step_ordinal+1)
 OR (OLD.state='intent' AND NEW.state='uncertain'
   AND NEW.next_step_ordinal=OLD.next_step_ordinal)
)
BEGIN
 SELECT RAISE(ABORT, 'preparation producer state transition is invalid');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_step_identity_immutable
BEFORE UPDATE OF repository,producer_id,ordinal,name,step_digest
ON managed_storage_preparation_steps
BEGIN
 SELECT RAISE(ABORT, 'preparation step identity is immutable');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_step_state_order
BEFORE UPDATE OF state,intent_token,outcome_code,exit_code,terminal_digest
ON managed_storage_preparation_steps
WHEN NOT (
 (OLD.state='planned' AND NEW.state='intent'
   AND OLD.intent_token IS NULL AND NEW.intent_token IS NOT NULL
   AND NEW.outcome_code IS NULL AND NEW.exit_code IS NULL AND NEW.terminal_digest IS NULL)
 OR (OLD.state='intent' AND NEW.state='terminal'
   AND OLD.intent_token IS NOT NULL AND NEW.intent_token=OLD.intent_token
   AND NEW.outcome_code IS NOT NULL AND NEW.terminal_digest IS NOT NULL)
 OR (OLD.state='intent' AND NEW.state='cleanup_unknown'
   AND OLD.intent_token IS NOT NULL AND NEW.intent_token=OLD.intent_token
   AND NEW.outcome_code='cleanup_unknown' AND NEW.exit_code IS NULL
   AND NEW.terminal_digest IS NULL)
)
BEGIN
 SELECT RAISE(ABORT, 'preparation step state transition is invalid');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_producer_retain
BEFORE DELETE ON managed_storage_preparation_producers
BEGIN
 SELECT RAISE(ABORT, 'preparation producer tombstones are retained');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_step_retain
BEFORE DELETE ON managed_storage_preparation_steps
BEGIN
 SELECT RAISE(ABORT, 'preparation step tombstones are retained');
END;

-- Producer-linked roots stay fenced until the owner commits the exact
-- success-only aggregate settlement. These guards live in the additive schema
-- so older already-open writers are fenced by SQLite itself. They protect only
-- the exact linked root set and lease generation; quarantine remains allowed.
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_claim_insert_fence
BEFORE INSERT ON managed_storage_claims
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers producer
 JOIN managed_storage_claim_group_members m
   ON m.repository=producer.repository AND m.group_id=producer.group_id
 WHERE producer.repository=NEW.repository AND m.filesystem_id=NEW.filesystem_id
   AND (m.claim_id=NEW.claim_id OR m.predecessor_claim_id=NEW.claim_id
        OR m.root_identity=NEW.root_identity)
   AND __ROOT_UNRESOLVED_PRODUCERS__
)
BEGIN
 SELECT RAISE(ABORT, 'managed-storage root is held by an unresolved preparation producer');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_claim_update_fence
BEFORE UPDATE ON managed_storage_claims
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers producer
 JOIN managed_storage_claim_group_members m
   ON m.repository=producer.repository AND m.group_id=producer.group_id
 WHERE ((producer.repository=OLD.repository AND m.filesystem_id=OLD.filesystem_id
         AND (m.claim_id=OLD.claim_id OR m.predecessor_claim_id=OLD.claim_id
              OR m.root_identity=OLD.root_identity)
         AND __ROOT_UNRESOLVED_PRODUCERS__)
    OR (producer.repository=NEW.repository AND m.filesystem_id=NEW.filesystem_id
        AND (m.claim_id=NEW.claim_id OR m.predecessor_claim_id=NEW.claim_id
             OR m.root_identity=NEW.root_identity)
        AND __ROOT_UNRESOLVED_PRODUCERS__))
)
BEGIN
 SELECT RAISE(ABORT, 'managed-storage root is held by an unresolved preparation producer');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_claim_delete_fence
BEFORE DELETE ON managed_storage_claims
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers p
 JOIN managed_storage_claim_group_members m
   ON m.repository=p.repository AND m.group_id=p.group_id
 WHERE p.repository=OLD.repository AND m.filesystem_id=OLD.filesystem_id
   AND (m.claim_id=OLD.claim_id OR m.predecessor_claim_id=OLD.claim_id
        OR m.root_identity=OLD.root_identity)
)
BEGIN
 SELECT RAISE(ABORT, 'managed-storage root is held by an unresolved preparation producer');
END;

CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_lineage_insert_fence
BEFORE INSERT ON managed_storage_claim_lineage
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers producer
 JOIN managed_storage_claim_group_members m
   ON m.repository=producer.repository AND m.group_id=producer.group_id
 WHERE producer.repository=NEW.repository AND m.filesystem_id=NEW.filesystem_id
   AND (m.claim_id IN (NEW.claim_id,NEW.predecessor_claim_id,NEW.superseded_by_claim_id)
        OR m.predecessor_claim_id IN
           (NEW.claim_id,NEW.predecessor_claim_id,NEW.superseded_by_claim_id))
   AND __ROOT_UNRESOLVED_PRODUCERS__
)
BEGIN
 SELECT RAISE(ABORT, 'managed-storage lineage touches a root held by an unresolved preparation producer');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_lineage_update_fence
BEFORE UPDATE ON managed_storage_claim_lineage
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers producer
 JOIN managed_storage_claim_group_members m
   ON m.repository=producer.repository AND m.group_id=producer.group_id
 WHERE ((producer.repository=OLD.repository AND m.filesystem_id=OLD.filesystem_id
         AND (m.claim_id IN (OLD.claim_id,OLD.predecessor_claim_id,OLD.superseded_by_claim_id)
              OR m.predecessor_claim_id IN (OLD.claim_id,OLD.predecessor_claim_id,OLD.superseded_by_claim_id))
         AND __ROOT_UNRESOLVED_PRODUCERS__)
    OR (producer.repository=NEW.repository AND m.filesystem_id=NEW.filesystem_id
        AND (m.claim_id IN (NEW.claim_id,NEW.predecessor_claim_id,NEW.superseded_by_claim_id)
             OR m.predecessor_claim_id IN (NEW.claim_id,NEW.predecessor_claim_id,NEW.superseded_by_claim_id))
        AND __ROOT_UNRESOLVED_PRODUCERS__))
)
BEGIN
 SELECT RAISE(ABORT, 'managed-storage lineage touches a root held by an unresolved preparation producer');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_lineage_delete_fence
BEFORE DELETE ON managed_storage_claim_lineage
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers p
 JOIN managed_storage_claim_group_members m
   ON m.repository=p.repository AND m.group_id=p.group_id
 WHERE p.repository=OLD.repository AND m.filesystem_id=OLD.filesystem_id
   AND (m.claim_id IN (OLD.claim_id,OLD.predecessor_claim_id,OLD.superseded_by_claim_id)
        OR m.predecessor_claim_id IN
           (OLD.claim_id,OLD.predecessor_claim_id,OLD.superseded_by_claim_id))
)
BEGIN
 SELECT RAISE(ABORT, 'managed-storage lineage touches a root held by an unresolved preparation producer');
END;

CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_group_update_fence
BEFORE UPDATE ON managed_storage_claim_groups
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers p
 WHERE p.repository=OLD.repository AND p.group_id=OLD.group_id
)
AND NOT (
 OLD.state='reserved' AND OLD.receipt_digest IS NULL
 AND NEW.state='settled'
 AND NEW.receipt_digest IS NOT NULL
 AND length(NEW.receipt_digest)=64
 AND NEW.receipt_digest NOT GLOB '*[^0-9a-f]*'
 AND NEW.repository IS OLD.repository
 AND NEW.group_id IS OLD.group_id
 AND NEW.request_id IS OLD.request_id
 AND NEW.lease_id IS OLD.lease_id
 AND NEW.generation IS OLD.generation
 AND NEW.materialization IS OLD.materialization
 AND NEW.root_set_digest IS OLD.root_set_digest
 AND NEW.pre_inventory_digest IS OLD.pre_inventory_digest
 AND NEW.member_manifest_digest IS OLD.member_manifest_digest
 AND NEW.manifest_digest IS OLD.manifest_digest
 AND NEW.member_count IS OLD.member_count
 AND NEW.created_at IS OLD.created_at
 AND NEW.updated_at >= OLD.updated_at
 AND (SELECT COUNT(*) FROM managed_storage_claim_group_members m
      WHERE m.repository=OLD.repository AND m.group_id=OLD.group_id)=OLD.member_count
 AND EXISTS (
   SELECT 1 FROM managed_storage_preparation_producers p
   WHERE p.repository=OLD.repository AND p.group_id=OLD.group_id
     AND p.request_id=OLD.request_id AND p.lease_id=OLD.lease_id
     AND p.generation=OLD.generation AND p.materialization=OLD.materialization
     AND p.root_set_digest=OLD.root_set_digest
     AND p.pre_inventory_digest=OLD.pre_inventory_digest
     AND p.member_manifest_digest=OLD.member_manifest_digest
     AND p.manifest_digest=OLD.manifest_digest
     AND p.state='steps_complete' AND p.step_count>0
     AND p.next_step_ordinal=p.step_count
     AND (SELECT COUNT(*) FROM managed_storage_preparation_steps s
          WHERE s.repository=p.repository AND s.producer_id=p.producer_id)=p.step_count
     AND (SELECT MIN(ordinal) FROM managed_storage_preparation_steps s
          WHERE s.repository=p.repository AND s.producer_id=p.producer_id)=0
     AND (SELECT MAX(ordinal) FROM managed_storage_preparation_steps s
          WHERE s.repository=p.repository AND s.producer_id=p.producer_id)=p.step_count-1
     AND NOT EXISTS (
       SELECT 1 FROM managed_storage_preparation_steps s
       WHERE s.repository=p.repository AND s.producer_id=p.producer_id
         AND (s.state IS NOT 'terminal' OR s.outcome_code IS NOT 'succeeded'
              OR s.exit_code IS NOT 0 OR s.intent_token IS NULL
              OR length(s.intent_token) IS NOT 64
              OR s.intent_token GLOB '*[^0-9a-f]*'
              OR s.step_digest IS NULL OR length(s.step_digest) IS NOT 64
              OR s.step_digest GLOB '*[^0-9a-f]*'
              OR s.terminal_digest IS NULL OR length(s.terminal_digest) IS NOT 64
              OR s.terminal_digest GLOB '*[^0-9a-f]*')
     )
     AND EXISTS (
       SELECT 1 FROM managed_storage_preparation_settlement_proofs proof
       WHERE proof.repository=p.repository AND proof.group_id=p.group_id
         AND proof.request_id=p.request_id AND proof.lease_id=p.lease_id
         AND proof.generation=p.generation
         AND proof.materialization=p.materialization
         AND proof.root_set_digest=p.root_set_digest
         AND proof.pre_inventory_digest=p.pre_inventory_digest
         AND proof.member_manifest_digest=p.member_manifest_digest
         AND proof.manifest_digest=p.manifest_digest
         AND proof.producer_id=p.producer_id
         AND proof.plan_digest=p.plan_digest
         AND proof.aggregate_digest=NEW.receipt_digest
     )
 )
)
BEGIN
 SELECT RAISE(ABORT, 'managed-storage group is held by an unresolved preparation producer');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_group_delete_fence
BEFORE DELETE ON managed_storage_claim_groups
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers p
 WHERE p.repository=OLD.repository AND p.group_id=OLD.group_id
)
BEGIN
 SELECT RAISE(ABORT, 'managed-storage group is held by an unresolved preparation producer');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_group_member_insert_fence
BEFORE INSERT ON managed_storage_claim_group_members
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers producer
 JOIN managed_storage_claim_group_members held
   ON held.repository=producer.repository AND held.group_id=producer.group_id
 WHERE producer.repository=NEW.repository
   AND (producer.group_id=NEW.group_id
        OR (held.filesystem_id=NEW.filesystem_id
            AND (held.claim_id IN (NEW.claim_id,NEW.predecessor_claim_id)
                 OR held.predecessor_claim_id IN (NEW.claim_id,NEW.predecessor_claim_id)
                 OR held.root_identity=NEW.root_identity)
            AND __ROOT_UNRESOLVED_PRODUCERS__))
)
BEGIN
 SELECT RAISE(ABORT, 'managed-storage group members are held by an unresolved preparation producer');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_group_member_update_fence
BEFORE UPDATE ON managed_storage_claim_group_members
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers p
 JOIN managed_storage_claim_group_members held
   ON held.repository=p.repository AND held.group_id=p.group_id
 WHERE (p.repository=OLD.repository
        AND (p.group_id=OLD.group_id
             OR (held.filesystem_id=OLD.filesystem_id
                 AND (held.claim_id IN (OLD.claim_id,OLD.predecessor_claim_id)
                      OR held.predecessor_claim_id IN (OLD.claim_id,OLD.predecessor_claim_id)
                      OR held.root_identity=OLD.root_identity))))
    OR (p.repository=NEW.repository
        AND (p.group_id=NEW.group_id
             OR (held.filesystem_id=NEW.filesystem_id
                 AND (held.claim_id IN (NEW.claim_id,NEW.predecessor_claim_id)
                      OR held.predecessor_claim_id IN (NEW.claim_id,NEW.predecessor_claim_id)
                      OR held.root_identity=NEW.root_identity))))
)
BEGIN
 SELECT RAISE(ABORT, 'managed-storage group members are held by an unresolved preparation producer');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_group_member_delete_fence
BEFORE DELETE ON managed_storage_claim_group_members
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers p
 JOIN managed_storage_claim_group_members held
   ON held.repository=p.repository AND held.group_id=p.group_id
 WHERE p.repository=OLD.repository
   AND (p.group_id=OLD.group_id
        OR (held.filesystem_id=OLD.filesystem_id
            AND (held.claim_id IN (OLD.claim_id,OLD.predecessor_claim_id)
                 OR held.predecessor_claim_id IN (OLD.claim_id,OLD.predecessor_claim_id)
                 OR held.root_identity=OLD.root_identity)))
)
BEGIN
 SELECT RAISE(ABORT, 'managed-storage group members are held by an unresolved preparation producer');
END;

CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_lease_identity_fence
BEFORE UPDATE OF lease_id,request_id,request_digest,repository,worktree_fingerprint,
 run_id,generation,ownership_token,holder_pid,created_at,released_at ON resource_leases
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers p
 WHERE p.lease_id=OLD.lease_id AND p.generation=OLD.generation
)
 AND (NEW.lease_id IS NOT OLD.lease_id OR NEW.request_id IS NOT OLD.request_id
      OR NEW.request_digest IS NOT OLD.request_digest OR NEW.repository IS NOT OLD.repository
      OR NEW.worktree_fingerprint IS NOT OLD.worktree_fingerprint
      OR NEW.run_id IS NOT OLD.run_id OR NEW.generation IS NOT OLD.generation
      OR NEW.ownership_token IS NOT OLD.ownership_token
      OR NEW.holder_pid IS NOT OLD.holder_pid
      OR NEW.created_at IS NOT OLD.created_at
      OR (NEW.released_at IS NOT OLD.released_at AND NOT (
          OLD.state IN ('active','quarantined')
          AND OLD.released_at IS NULL
          AND NEW.state='released'
          AND NEW.released_at IS NOT NULL
          AND NEW.released_at=NEW.updated_at
          AND NOT EXISTS (
              SELECT 1 FROM resource_supervised_capacity_holds h
              WHERE h.lease_id=OLD.lease_id AND h.generation=OLD.generation
          )
          AND NOT (__OLD_UNRESOLVED_PRODUCERS__)
      )))
BEGIN
 SELECT RAISE(ABORT, 'resource lease identity is held by an unresolved preparation producer');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_lease_state_fence
BEFORE UPDATE OF state ON resource_leases
WHEN NEW.state IS NOT OLD.state
 AND EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers p
 WHERE p.lease_id=OLD.lease_id AND p.generation=OLD.generation
)
 AND NOT (
     (NEW.state='quarantined' AND OLD.state!='released')
     OR (OLD.state IN ('active','quarantined')
         AND OLD.released_at IS NULL
         AND NEW.state='released'
         AND NEW.released_at IS NOT NULL
         AND NEW.released_at=NEW.updated_at
         AND NOT EXISTS (
             SELECT 1 FROM resource_supervised_capacity_holds h
             WHERE h.lease_id=OLD.lease_id AND h.generation=OLD.generation
         )
         AND NOT (__OLD_UNRESOLVED_PRODUCERS__))
 )
BEGIN
 SELECT RAISE(ABORT, 'resource lease cannot leave quarantine-safe states while preparation is unresolved');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_lease_delete_fence
BEFORE DELETE ON resource_leases
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers p
 WHERE p.lease_id=OLD.lease_id AND p.generation=OLD.generation
)
BEGIN
 SELECT RAISE(ABORT, 'resource lease is held by an unresolved preparation producer');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_allocation_insert_fence
BEFORE INSERT ON resource_allocations
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers p
 JOIN resource_leases l ON l.lease_id=p.lease_id AND l.generation=p.generation
 WHERE l.lease_id=NEW.lease_id
)
BEGIN
 SELECT RAISE(ABORT, 'resource allocations are held by an unresolved preparation producer');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_allocation_update_fence
BEFORE UPDATE ON resource_allocations
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers p
 JOIN resource_leases l ON l.lease_id=p.lease_id AND l.generation=p.generation
 WHERE l.lease_id=OLD.lease_id OR l.lease_id=NEW.lease_id
)
BEGIN
 SELECT RAISE(ABORT, 'resource allocations are held by an unresolved preparation producer');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_allocation_delete_fence
BEFORE DELETE ON resource_allocations
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers p
 JOIN resource_leases l ON l.lease_id=p.lease_id AND l.generation=p.generation
 WHERE l.lease_id=OLD.lease_id
)
 AND NOT (
     OLD.kind='capacity'
     AND EXISTS (
         SELECT 1 FROM resource_leases l
         WHERE l.lease_id=OLD.lease_id AND l.state='quarantined'
           AND EXISTS (
               SELECT 1 FROM resource_reap_observations r
               WHERE r.lease_id=l.lease_id AND r.generation=l.generation
           )
           AND NOT EXISTS (
               SELECT 1 FROM resource_supervised_capacity_holds h
               WHERE h.lease_id=l.lease_id AND h.generation=l.generation
           )
           AND NOT (__CURRENT_UNRESOLVED_PRODUCERS__)
     )
 )
BEGIN
 SELECT RAISE(ABORT, 'resource allocations are held by an unresolved preparation producer');
END;
CREATE TRIGGER IF NOT EXISTS managed_storage_preparation_reaper_skip
BEFORE INSERT ON resource_reap_observations
WHEN EXISTS (
 SELECT 1 FROM managed_storage_preparation_producers p
 WHERE p.lease_id=NEW.lease_id
)
 AND NOT EXISTS (
     SELECT 1 FROM resource_leases l
     WHERE l.lease_id=NEW.lease_id AND l.generation=NEW.generation
       AND l.state='quarantined'
       AND NOT EXISTS (
           SELECT 1 FROM resource_supervised_capacity_holds h
           WHERE h.lease_id=l.lease_id AND h.generation=l.generation
       )
       AND NOT (__CURRENT_UNRESOLVED_PRODUCERS__)
 )
BEGIN
 SELECT RAISE(IGNORE);
END;
"#;
