//! The read-only review of a maintenance lock.

use super::*;

pub(super) fn refusal(code: &str, message: impl Into<String>) -> Refusal {
    Refusal {
        code: code.to_string(),
        message: message.into(),
    }
}

pub(super) fn empty_plan() -> GitMaintenanceLockPlan {
    GitMaintenanceLockPlan {
        schema_version: PLAN_SCHEMA_VERSION,
        action: "plan",
        status: PlanStatus::Refused,
        eligible: false,
        repository_root: None,
        git_common_dir: None,
        objects_dir: None,
        target: None,
        boot_proof: None,
        file: None,
        confirmation_sha256: None,
        refusals: Vec::new(),
    }
}

pub(crate) fn plan(cwd: &Path) -> GitMaintenanceLockPlan {
    collect_plan(cwd, read_boot_proof()).0
}

#[cfg(test)]
pub(super) fn plan_with_boot(cwd: &Path, boot: Option<BootProof>) -> GitMaintenanceLockPlan {
    let result = boot.ok_or_else(|| "test supplied an unknown boot time".to_string());
    collect_plan(cwd, result).0
}
