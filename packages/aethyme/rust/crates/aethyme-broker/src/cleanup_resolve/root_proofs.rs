//! Proving a recovery root is available from delivery.

use super::*;

pub(super) fn root_available_from_delivery(
    repository: &GitRepo,
    object_id: &str,
    delivery_targets: &[String],
) -> Result<bool, String> {
    for target in delivery_targets_prefer_exact(object_id, delivery_targets) {
        match repository.is_ancestor_checked(object_id, target) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(error) => {
                return Err(format!(
                    "cannot check recovery root {object_id} against delivery target {target}: {error}"
                ));
            }
        }
    }
    Ok(false)
}

pub(super) fn recovery_root_proofs_for_plan_parts(
    repository: &GitRepo,
    head: &str,
    branch_ref: &str,
    branch_tip: Option<&str>,
    checkout_branch: (Option<&str>, Option<&str>),
    delivery_targets: &[String],
    ancestry_memo: &PlanAncestryMemo,
) -> Result<Vec<RecoveryRootProof>, String> {
    let (checkout_branch_ref, checkout_branch_tip) = checkout_branch;
    recovery_root_identities_for_plan_parts(
        head,
        branch_ref,
        branch_tip,
        checkout_branch_ref,
        checkout_branch_tip,
    )?
    .into_iter()
    .map(|(ref_name, object_id)| {
        Ok(RecoveryRootProof {
            available_from_delivery: root_available_from_delivery_during_plan(
                repository,
                &object_id,
                delivery_targets,
                ancestry_memo,
            )?,
            ref_name,
            object_id,
        })
    })
    .collect()
}

pub(super) fn root_available_from_delivery_during_plan(
    repository: &GitRepo,
    object_id: &str,
    delivery_targets: &[String],
    ancestry_memo: &PlanAncestryMemo,
) -> Result<bool, String> {
    for target in delivery_targets_prefer_exact(object_id, delivery_targets) {
        match ancestry_memo.check(repository, object_id, target) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(error) => {
                return Err(format!(
                    "cannot check recovery root {object_id} against delivery target {target}: {error}"
                ));
            }
        }
    }
    Ok(false)
}
