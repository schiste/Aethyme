//! The values a reporting policy has when unset.

use super::*;

pub(super) fn default_reporting_schema_version() -> u32 {
    REVIEW_REPORTING_SCHEMA_VERSION
}

pub(super) fn default_true() -> bool {
    true
}

pub(super) fn default_max_findings() -> u32 {
    10
}

/// The ladder a repository gets when it configures none.
///
/// Deliberately opinionated rather than empty. An unconfigured repository that
/// turned routing on is the case this whole module exists for, and handing it
/// no vocabulary would leave it exactly where it started.
pub(super) fn default_severity() -> Vec<ReviewSeverity> {
    [
        (
            "P0",
            "ship-blocking: data loss, a security hole, a broken build, or a \
             correctness bug on a path users reach",
        ),
        (
            "P1",
            "must fix before merge: a real defect with a narrower trigger, or a \
             missing check the change itself depends on",
        ),
        (
            "P2",
            "worth fixing: maintainability, a gap in test coverage, a comment \
             that will mislead the next reader",
        ),
        ("P3", "optional: naming, style, preference"),
    ]
    .into_iter()
    .map(|(label, means)| ReviewSeverity {
        label: label.into(),
        means: means.into(),
    })
    .collect()
}
