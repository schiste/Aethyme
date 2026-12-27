//! Timing switches, identifiers and the clock.

pub use crate::telemetry_config::timings_enabled;
pub(super) use crate::telemetry_config::timings_enabled_from_env;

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

#[test]
fn telemetry_settings_require_explicit_consent() {
    for value in [" FALSE ", "unknown", "0", " NO ", "oFf"] {
        assert!(!timings_enabled(Some("true"), Some(value)), "{value}");
        assert!(!timings_enabled(None, Some(value)), "{value}");
    }
    for value in ["1", "TRUE", " on ", " YeS "] {
        assert!(timings_enabled(Some("CI"), Some(value)), "{value}");
    }
    assert!(timings_enabled(Some(" FALSE "), None));
    assert!(!timings_enabled(Some("build-server"), None));
    assert!(!timings_enabled(Some("1"), Some("  ")));
    assert!(timings_enabled(None, None));
}

#[test]
fn only_telemetry_config_reads_the_switches() {
    for source in [
        include_str!("../../cli/telemetry/recording_rules.rs"),
        include_str!("settings.rs"),
    ] {
        for name in ["\"AETHYME_MEASURE_OUTPUT\"", "\"AETHYME_ENV_TIMINGS\""] {
            assert!(!source.contains(name), "read {name} via telemetry_config");
        }
    }
}
