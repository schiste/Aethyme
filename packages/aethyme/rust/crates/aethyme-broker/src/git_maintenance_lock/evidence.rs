//! Collecting the evidence a plan is made of.

use super::*;

pub(super) fn collect_plan(
    cwd: &Path,
    boot_result: Result<BootProof, String>,
) -> (GitMaintenanceLockPlan, Option<PlanBinding>) {
    let mut plan = empty_plan();

    if let Some(message) = crate::git::session_commit_git_environment_refusal() {
        plan.refusals
            .push(refusal("inherited_git_routing", message));
        return (plan, None);
    }

    let boot = match boot_result {
        Ok(boot) => {
            plan.boot_proof = Some(boot.clone());
            Some(boot)
        }
        Err(message) => {
            plan.refusals.push(refusal("boot_time_unknown", message));
            None
        }
    };

    let context = match capture_repository_context(cwd) {
        Ok(context) => context,
        Err(reason) => {
            plan.refusals.push(reason);
            return (plan, None);
        }
    };

    plan.repository_root = Some(context.repository_root.display().to_string());
    plan.git_common_dir = Some(context.common_dir.display().to_string());
    plan.objects_dir = Some(context.objects_dir.display().to_string());
    let target = context.objects_dir.join(LOCK_FILE_NAME);
    plan.target = Some(target.display().to_string());

    match unresolved_repository_wide_mutation(cwd) {
        Ok(true) => plan.refusals.push(refusal(
            "unresolved_repository_mutation",
            "a repository-wide coordinated Git mutation is still running or has an unknown outcome",
        )),
        Ok(false) => {}
        Err(message) => plan
            .refusals
            .push(refusal("repository_state_unavailable", message)),
    }

    let directory = match open_objects_directory(&context.objects_dir, &context.objects_identity) {
        Ok(directory) => directory,
        Err(reason) => {
            plan.refusals.push(reason);
            return (plan, None);
        }
    };
    let file = match inspect_lock_file(&directory, &target) {
        Ok(file) => {
            plan.file = Some(file.clone());
            file
        }
        Err(reason) => {
            plan.refusals.push(reason);
            return (plan, None);
        }
    };

    if file.size != 0 {
        plan.refusals.push(refusal(
            "lock_not_empty",
            "the maintenance lock contains bytes; it was retained",
        ));
    }
    let effective_uid = effective_uid();
    if file.uid != effective_uid {
        plan.refusals.push(refusal(
            "lock_owner_mismatch",
            "the maintenance lock is not owned by the current effective user",
        ));
    }
    if file.links != 1 {
        plan.refusals.push(refusal(
            "lock_link_count",
            "the maintenance lock does not have exactly one hard link",
        ));
    }
    if let Some(boot) = &boot {
        for (name, timestamp) in [("mtime", &file.modified), ("ctime", &file.changed)] {
            if timestamp >= &boot.safe_before {
                plan.refusals.push(refusal(
                    "lock_not_proven_preboot",
                    format!(
                        "the lock {name} is not strictly before the current boot minus the safety margin"
                    ),
                ));
            }
        }
        if let Some(birth) = &file.birth
            && birth >= &boot.safe_before
        {
            plan.refusals.push(refusal(
                "lock_not_proven_preboot",
                "the lock birth time is not strictly before the current boot minus the safety margin",
            ));
        }
    }

    if !plan.refusals.is_empty() {
        return (plan, None);
    }

    let binding = PlanBinding {
        schema_version: PLAN_SCHEMA_VERSION,
        repository: context.repository_identity,
        git_common_dir: context.common_identity,
        objects_dir: context.objects_identity,
        lock_file_name: LOCK_FILE_NAME,
        file,
        boot_proof: boot.expect("no boot-time refusal implies a boot proof"),
    };
    match binding_digest(&binding) {
        Ok(digest) => {
            plan.status = PlanStatus::Eligible;
            plan.eligible = true;
            plan.confirmation_sha256 = Some(digest);
            (plan, Some(binding))
        }
        Err(message) => {
            plan.refusals.push(refusal("plan_digest_failed", message));
            (plan, None)
        }
    }
}

fn unresolved_repository_wide_mutation(cwd: &Path) -> Result<bool, String> {
    let mut snapshot = crate::Broker::open_snapshot(cwd)
        .map_err(|error| format!("cannot read the broker operation snapshot: {error}"))?;
    let pending = snapshot
        .store()
        .pending_coordinated_operations()
        .map_err(|error| format!("cannot read unresolved coordinated operations: {error}"))?;
    Ok(pending.iter().any(|operation| {
        operation.provider == crate::OperationProvider::Git
            && operation.effect != crate::OperationEffect::Read
            && matches!(
                operation.status,
                crate::OperationStatus::Running | crate::OperationStatus::OutcomeUnknown
            )
    }))
}
