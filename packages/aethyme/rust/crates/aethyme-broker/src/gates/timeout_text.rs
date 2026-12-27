//! Failures that bypass the cache.

use super::*;

pub(super) const TIMEOUT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON: &str =
    "test output contained timeout text; rerun instead of reusing this failure";

pub(super) const ENVIRONMENT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON: &str =
    "test failure log contained environment error text; rerun instead of reusing this failure";

/// Why this completed test failure must not satisfy a later cache lookup.
///
/// With environment text in the log the tests did fail, but an environment
/// problem may be why, so the row is cleared whatever the gate's cache
/// setting: advisory readers of uncleared failures do not know that setting.
pub(super) fn test_failure_cache_bypass_reason(
    environment_text_test_failure: bool,
    early_verification: bool,
    cache_enabled: bool,
    status: GateStatus,
    failure_class: Option<GateFailureClass>,
    log_path: &Path,
) -> Option<&'static str> {
    if environment_text_test_failure {
        return Some(ENVIRONMENT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON);
    }
    (!early_verification
        && should_bypass_timeout_text_test_failure_cache(
            cache_enabled,
            status,
            failure_class,
            log_path,
        ))
    .then_some(TIMEOUT_TEXT_TEST_FAILURE_CACHE_BYPASS_REASON)
}

pub(super) fn should_bypass_timeout_text_test_failure_cache(
    cache_enabled: bool,
    status: GateStatus,
    failure_class: Option<GateFailureClass>,
    log_path: &Path,
) -> bool {
    if !cache_enabled
        || status != GateStatus::Fail
        || failure_class != Some(GateFailureClass::TestFailure)
        || !bounded_log::has_test_timeout_text(log_path)
    {
        return false;
    }
    true
}
