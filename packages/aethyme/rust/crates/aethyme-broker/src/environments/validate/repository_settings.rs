//! Checks on budgets and keep-awake settings.

use super::Collector;
use crate::environments::spec::EnvironmentsFile;

/// Budgets must be positive, and a memory budget must name a declared
/// profile (it is measured per profile). Time metric names are free: hooks
/// may report their own.
pub(super) fn validate_budgets(c: &mut Collector<'_>, file: &EnvironmentsFile) {
    for (metric, seconds) in &file.budgets.seconds {
        if metric.is_empty() || *seconds == 0 {
            c.push(
                "invalid_budget",
                None,
                None,
                Some("budgets.seconds"),
                format!(
                    "budget {metric:?} must be a non-empty name with a positive number of seconds"
                ),
                "e.g. [budgets.seconds] \"up.backend\" = 30",
            );
        }
    }
    for (profile, mib) in &file.budgets.memory_mib {
        if *mib == 0 {
            c.push(
                "invalid_budget",
                Some(profile),
                None,
                Some("budgets.memory_mib"),
                format!("memory budget for {profile:?} must be a positive number of MiB"),
                "e.g. [budgets.memory_mib] backend = 350",
            );
        } else if !file.profiles.iter().any(|p| &p.name == profile) {
            c.push(
                "unknown_profile",
                Some(profile),
                None,
                Some("budgets.memory_mib"),
                format!("memory budget names {profile:?}, which is not a declared profile"),
                "use a profile name from [[profiles]]",
            );
        }
    }
}

/// Repository keep-awake caps: a pin cap of 0 (no new pins) or 60 s to the
/// 24 h ceiling, the same range the host accepts.
pub(super) fn validate_keep_awake(c: &mut Collector<'_>, file: &EnvironmentsFile) {
    let max = super::super::activity::MAX_PIN.as_secs();
    if let Some(cap) = file.max_pin_seconds
        && cap != 0
        && !(60..=max).contains(&cap)
    {
        c.push(
            "invalid_keep_awake_cap",
            None,
            None,
            Some("max_pin_seconds"),
            format!("max_pin_seconds must be 0 or between 60 and {max}, found {cap}"),
            "e.g. max_pin_seconds = 7200",
        );
    }
}
