//! Enforcing the rules before a push.

use super::*;

/// The whole check, as push and submit run it. `None` when both rules are
/// off. Never fails: an invalid table warns and falls back to defaults, and a
/// change that cannot be measured is reported unmeasured.
pub(crate) fn check(
    root: &Path,
    base_ref: &str,
    head: &str,
    policy_text: Option<&str>,
) -> Option<FileRuleReport> {
    let (policy, config_warning) = FileRulesPolicy::from_config_text(policy_text);
    if policy.is_off() {
        return None;
    }
    let mut report = match measure_change(root, base_ref, head, &policy) {
        Ok(report) => report,
        Err(reason) => {
            let report = FileRuleReport::unmeasured(&policy, head, &reason);
            record_outcome(&report);
            report
        }
    };
    if let Some(warning) = config_warning {
        report.notices.insert(0, warning);
    }
    Some(report)
}

/// The check `broker push` runs before anything is pushed. `Err` is the
/// refusal reason, only ever for a measured violation.
pub(crate) fn enforce_before_push(
    root: &Path,
    base_ref: &str,
    head: &str,
    policy_text: Option<&str>,
) -> Result<Option<FileRuleReport>, String> {
    match check(root, base_ref, head, policy_text) {
        Some(report) if report.blocked => {
            Err(format!("{}\nNothing was pushed.", report.refusal_message()))
        }
        report => Ok(report),
    }
}
