//! Filling in the producer fence triggers.

use super::*;

/// This expression is shared by Rust admission/reaping and the SQLite
/// old-writer triggers. Its SQL expression arguments are fixed source literals
/// (or fixed bind placeholders), never caller-provided values.
pub(super) fn managed_storage_unresolved_producer_predicate_sql(
    lease_id_sql: &str,
    generation_sql: &str,
) -> String {
    format!(
        r#"EXISTS (
            SELECT 1 FROM managed_storage_preparation_producers p
            WHERE p.lease_id={lease_id_sql} AND p.generation={generation_sql}
              AND NOT (
                  p.state='steps_complete' AND p.step_count>0
                  AND p.next_step_ordinal=p.step_count
                  AND EXISTS (
                      SELECT 1
                      FROM managed_storage_claim_groups g
                      JOIN managed_storage_preparation_settlement_proofs proof
                        ON proof.repository=g.repository AND proof.group_id=g.group_id
                      WHERE g.repository=p.repository AND g.group_id=p.group_id
                        AND g.request_id=p.request_id AND g.lease_id=p.lease_id
                        AND g.generation=p.generation
                        AND g.materialization=p.materialization
                        AND g.root_set_digest=p.root_set_digest
                        AND g.pre_inventory_digest=p.pre_inventory_digest
                        AND g.member_manifest_digest=p.member_manifest_digest
                        AND g.manifest_digest=p.manifest_digest AND g.state='settled'
                        AND g.receipt_digest=proof.aggregate_digest
                        AND proof.repository=p.repository AND proof.group_id=p.group_id
                        AND proof.request_id=p.request_id AND proof.lease_id=p.lease_id
                        AND proof.generation=p.generation
                        AND proof.materialization=p.materialization
                        AND proof.root_set_digest=p.root_set_digest
                        AND proof.pre_inventory_digest=p.pre_inventory_digest
                        AND proof.member_manifest_digest=p.member_manifest_digest
                        AND proof.manifest_digest=p.manifest_digest
                        AND proof.producer_id=p.producer_id
                        AND proof.plan_digest=p.plan_digest
                  )
              )
        )"#
    )
}

pub(super) fn managed_storage_producer_fence_schema() -> String {
    let unresolved_old =
        managed_storage_unresolved_producer_predicate_sql("OLD.lease_id", "OLD.generation");
    let unresolved_current =
        managed_storage_unresolved_producer_predicate_sql("l.lease_id", "l.generation");
    let unresolved_root = managed_storage_unresolved_producer_predicate_sql(
        "producer.lease_id",
        "producer.generation",
    );
    MANAGED_STORAGE_PRODUCER_FENCE_SCHEMA_TEMPLATE
        .replace("__OLD_UNRESOLVED_PRODUCERS__", &unresolved_old)
        .replace("__CURRENT_UNRESOLVED_PRODUCERS__", &unresolved_current)
        .replace("__ROOT_UNRESOLVED_PRODUCERS__", &unresolved_root)
}
