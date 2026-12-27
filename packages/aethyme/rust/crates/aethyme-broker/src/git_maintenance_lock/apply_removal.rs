//! Applying a reviewed plan, which removes the lock.

use super::*;

pub(crate) fn apply(cwd: &Path, confirmation: &str) -> GitMaintenanceLockApplyReport {
    apply_with_boot_result(cwd, confirmation, read_boot_proof())
}

#[cfg(test)]
pub(super) fn apply_with_boot(
    cwd: &Path,
    confirmation: &str,
    boot: Option<BootProof>,
) -> GitMaintenanceLockApplyReport {
    let result = boot.ok_or_else(|| "test supplied an unknown boot time".to_string());
    apply_with_boot_result(cwd, confirmation, result)
}

fn apply_with_boot_result(
    cwd: &Path,
    confirmation: &str,
    boot_result: Result<BootProof, String>,
) -> GitMaintenanceLockApplyReport {
    let mut report = GitMaintenanceLockApplyReport {
        schema_version: PLAN_SCHEMA_VERSION,
        action: "apply",
        status: ApplyStatus::Refused,
        confirmation_sha256: confirmation.to_string(),
        target: None,
        intent: None,
        receipt: None,
        target_unlinked: false,
        objects_directory_synced: false,
        receipt_written: false,
        refusals: Vec::new(),
        next_action: None,
    };
    if !valid_digest(confirmation) {
        report.refusals.push(refusal(
            "invalid_confirmation",
            "--confirm must be a full 64-character SHA-256 digest",
        ));
        return report;
    }

    let (initial, _) = collect_plan(cwd, boot_result.clone());
    report.target.clone_from(&initial.target);
    if !initial.eligible {
        report.refusals = initial.refusals;
        return report;
    }
    if initial.confirmation_sha256.as_deref() != Some(confirmation) {
        report.refusals.push(refusal(
            "confirmation_mismatch",
            "the confirmation does not match the current exact lock identity; review a fresh plan",
        ));
        return report;
    }

    let context = match capture_repository_context(cwd) {
        Ok(context) => context,
        Err(reason) => {
            report.refusals.push(reason);
            return report;
        }
    };
    let main_root = &context.repository_root;
    let (_repository_key, mut write_guard) =
        match crate::operations::try_acquire_local_repository_write_lock_as(
            main_root,
            &context.checkout,
            "git_maintenance_lock_apply",
            None,
        ) {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                report.refusals.push(refusal(
                    "repository_write_lock_busy",
                    "a coordinated repository writer holds one of the required write-lock lanes",
                ));
                return report;
            }
            Err(error) => {
                report.refusals.push(refusal(
                    "repository_write_lock_unavailable",
                    format!("cannot acquire both repository write-lock lanes: {error}"),
                ));
                return report;
            }
        };

    // Name each step in the holder record, so a write refused behind this
    // exclusive hold says what it waits for.
    write_guard.record_phase("re-planning under the write locks");
    let (locked_plan, binding) = collect_plan(cwd, boot_result.clone());
    if !locked_plan.eligible {
        report.refusals = locked_plan.refusals;
        report.target.clone_from(&locked_plan.target);
        return report;
    }
    if locked_plan.confirmation_sha256.as_deref() != Some(confirmation) {
        report.refusals.push(refusal(
            "lock_changed_after_plan",
            "the repository, parent directories, boot proof, or lock-file identity changed under the write locks; retain the lock and review a fresh plan",
        ));
        report.target.clone_from(&locked_plan.target);
        return report;
    }
    let Some(binding) = binding else {
        report.refusals.push(refusal(
            "lock_binding_unavailable",
            "the reviewed lock identity could not be re-established",
        ));
        return report;
    };

    write_guard.record_phase("writing the recovery intent");
    let recovery_directory = match ensure_recovery_directory(main_root) {
        Ok(path) => path,
        Err(message) => {
            report
                .refusals
                .push(refusal("recovery_directory_unavailable", message));
            return report;
        }
    };
    let intent_path = recovery_directory.join(format!("intent-{confirmation}.json"));
    report.intent = Some(intent_path.display().to_string());
    let intent = RecoveryRecord {
        schema_version: PLAN_SCHEMA_VERSION,
        phase: "intent",
        confirmation_sha256: confirmation,
        repository_root: main_root.display().to_string(),
        target: locked_plan.target.as_deref().unwrap_or_default(),
        binding: &binding,
        target_unlinked: false,
        objects_directory_synced: false,
    };
    let intent_bytes = match serde_json::to_vec_pretty(&intent) {
        Ok(mut bytes) => {
            bytes.push(b'\n');
            bytes
        }
        Err(error) => {
            report.refusals.push(refusal(
                "intent_serialization_failed",
                format!("cannot serialize recovery intent: {error}"),
            ));
            return report;
        }
    };
    match crate::atomic_file::write_synced_if_absent(&intent_path, &intent_bytes) {
        Ok(true) => {}
        Ok(false) => {
            report.refusals.push(refusal(
                "intent_already_exists",
                "a recovery intent already exists for this exact plan; inspect it and the target before creating a fresh plan",
            ));
            return report;
        }
        Err(error) => {
            report.refusals.push(refusal(
                "intent_write_failed",
                format!("the durable recovery intent was not established: {error}"),
            ));
            return report;
        }
    }

    // Re-read every bound fact after the durable intent and immediately before
    // the one unlink. The intent is preserved if this check refuses.
    let (final_plan, _) = collect_plan(cwd, boot_result);
    if !final_plan.eligible || final_plan.confirmation_sha256.as_deref() != Some(confirmation) {
        report.refusals = final_plan.refusals;
        if report.refusals.is_empty() {
            report.refusals.push(refusal(
                "lock_changed_before_unlink",
                "the reviewed identity changed after the durable intent; the lock was retained",
            ));
        }
        report.target.clone_from(&final_plan.target);
        report.next_action = Some(
            "inspect the preserved intent and current maintenance.lock, then review a fresh plan; do not retry this digest"
                .into(),
        );
        return report;
    }

    write_guard.record_phase("removing the reviewed lock");
    let unlink_context = match capture_repository_context(cwd) {
        Ok(context) => context,
        Err(reason) => {
            report.refusals.push(reason);
            return report;
        }
    };
    if unlink_context.repository_identity != binding.repository
        || unlink_context.common_identity != binding.git_common_dir
        || unlink_context.objects_identity != binding.objects_dir
    {
        report.refusals.push(refusal(
            "parent_changed_before_unlink",
            "a canonical repository, common-directory, or objects-directory identity changed; the lock was retained",
        ));
        report.next_action = Some("inspect the preserved intent and review a fresh plan".into());
        return report;
    }
    let target = unlink_context.objects_dir.join(LOCK_FILE_NAME);
    report.target = Some(target.display().to_string());
    let objects_directory =
        match open_objects_directory(&unlink_context.objects_dir, &binding.objects_dir) {
            Ok(directory) => directory,
            Err(reason) => {
                report.refusals.push(reason);
                report.next_action =
                    Some("inspect the preserved intent and review a fresh plan".into());
                return report;
            }
        };
    if let Err(reason) = unlink_reviewed_lock(
        &objects_directory,
        &unlink_context.objects_dir,
        &binding.objects_dir,
        &target,
        &binding.file,
    ) {
        report.refusals.push(reason);
        report.next_action =
            Some("inspect the target and preserved intent before planning again".into());
        return report;
    }
    report.target_unlinked = true;

    report.objects_directory_synced = objects_directory.sync_all().is_ok();
    let receipt_path = recovery_directory.join(format!("receipt-{confirmation}.json"));
    report.receipt = Some(receipt_path.display().to_string());
    let receipt_target = target.display().to_string();
    let receipt = RecoveryRecord {
        schema_version: PLAN_SCHEMA_VERSION,
        phase: "receipt",
        confirmation_sha256: confirmation,
        repository_root: main_root.display().to_string(),
        target: &receipt_target,
        binding: &binding,
        target_unlinked: true,
        objects_directory_synced: report.objects_directory_synced,
    };
    let receipt_bytes = match serde_json::to_vec_pretty(&receipt) {
        Ok(mut bytes) => {
            bytes.push(b'\n');
            bytes
        }
        Err(error) => {
            report.status = ApplyStatus::RemovedReceiptFailure;
            report.refusals.push(refusal(
                "receipt_serialization_failed",
                format!("the lock was unlinked but its receipt could not be serialized: {error}"),
            ));
            report.next_action = Some(
                "do not retry the unlink; inspect the intent and target, then preserve an operator receipt"
                    .into(),
            );
            return report;
        }
    };
    match crate::atomic_file::write_synced_if_absent(&receipt_path, &receipt_bytes) {
        Ok(true) => report.receipt_written = true,
        Ok(false) => report.refusals.push(refusal(
            "receipt_already_exists",
            "the lock was unlinked but a receipt already exists for this digest",
        )),
        Err(error) => report.refusals.push(refusal(
            "receipt_write_failed",
            format!("the lock was unlinked but the durable receipt failed: {error}"),
        )),
    }
    let target_absent = match lock_entry_absent(&objects_directory) {
        Ok(absent) => absent,
        Err(reason) => {
            report.status = ApplyStatus::RemovedReceiptFailure;
            report.refusals.push(reason);
            report.next_action = Some(
                "the target was unlinked; do not retry this digest. Inspect the durable intent, receipt, and exact lock path"
                    .into(),
            );
            return report;
        }
    };
    if !report.receipt_written || !report.objects_directory_synced {
        report.status = ApplyStatus::RemovedReceiptFailure;
        report.next_action = Some(
            "the target may already be gone; do not retry this digest. Inspect the intent, receipt path, and exact lock path"
                .into(),
        );
    } else if !target_absent {
        report.status = ApplyStatus::RemovedButLockReappeared;
        report.refusals.push(refusal(
            "lock_reappeared_after_unlink",
            "a directory entry appeared at the exact path after unlink; it was not removed",
        ));
        report.next_action = Some("review a fresh plan for the newly present lock".into());
    } else {
        report.status = ApplyStatus::Removed;
    }
    report
}
