//! Timing switches, identifiers and the clock.

/// Whether to record lifecycle timings, from `CI` and the
/// `AETHYME_ENV_TIMINGS` opt-in. An explicit opt-in or opt-out wins; without
/// one, any CI environment (`CI` set to anything but empty, `0` or `false`)
/// turns recording off.
pub fn timings_enabled(ci: Option<&str>, opt_in: Option<&str>) -> bool {
    let truthy = |value: &str| !matches!(value.trim(), "" | "0" | "false" | "no" | "off");
    match opt_in {
        Some(value) if !value.trim().is_empty() => truthy(value),
        _ => !ci.is_some_and(truthy),
    }
}

pub(super) fn timings_enabled_from_env() -> bool {
    let var = |name: &str| std::env::var(name).ok();
    timings_enabled(var("CI").as_deref(), var("AETHYME_ENV_TIMINGS").as_deref())
}

/// `env-` plus 12 lowercase hex: the only shape an id has, checked before an
/// id ever becomes part of a path.
pub fn valid_env_id(value: &str) -> bool {
    value.len() == 16
        && value.starts_with("env-")
        && value[4..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
