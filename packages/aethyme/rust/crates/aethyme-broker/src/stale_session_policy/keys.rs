//! Validating the `[cleanup]` keys of this policy.

use super::*;

/// Whether `key` is one of this policy's `[cleanup]` keys.
pub(crate) fn is_policy_key(key: &str) -> bool {
    matches!(
        key,
        LANDED_KEY | PUSHED_KEY | UNPUSHED_KEY | NOTICE_KEY | AUTO_CLOSE_KEY | RESCUE_KEY
    )
}

/// Validate one of this policy's `[cleanup]` values.
pub(crate) fn validate_key(key: &str, value: &toml::Value) -> Result<(), String> {
    if key == AUTO_CLOSE_KEY {
        return value
            .as_bool()
            .map(|_| ())
            .ok_or_else(|| format!("[cleanup] {key} must be true or false"));
    }
    if key == RESCUE_KEY {
        return parse_rescue_days(value).map(|_| ());
    }
    parse_hours(key, value).map(|_| ())
}

/// The days [`RESCUE_KEY`] names: a whole number from 0 (off) to a year.
pub(crate) fn parse_rescue_days(value: &toml::Value) -> Result<i64, String> {
    match value.as_integer() {
        Some(days) if (0..=MAX_RESCUE_DAYS).contains(&days) => Ok(days),
        _ => Err(format!(
            "[cleanup] {RESCUE_KEY} must be a whole number of days from 0 (off) to {MAX_RESCUE_DAYS}"
        )),
    }
}

/// The hours one key names, validated: a whole number of hours, at least one
/// for a window (zero allowed for the notice, which then is off), at most a
/// year.
pub(crate) fn parse_hours(key: &str, value: &toml::Value) -> Result<i64, String> {
    let minimum = if key == NOTICE_KEY { 0 } else { 1 };
    match value.as_integer() {
        Some(hours) if (minimum..=MAX_HOURS).contains(&hours) => Ok(hours),
        _ => Err(format!(
            "[cleanup] {key} must be a whole number of hours from {minimum} to {MAX_HOURS}"
        )),
    }
}
