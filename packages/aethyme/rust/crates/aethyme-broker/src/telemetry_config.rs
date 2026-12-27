//! Read at invocation time so one command's choices never affect the next.

mod output;
pub(crate) use output::{OutputMode, output_mode};

fn affirmative(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

pub(crate) fn output_measurement_opted_in() -> bool {
    output_mode() == OutputMode::Full
}

/// An explicit opt-in or opt-out wins. Otherwise CI disables recording,
/// including CI systems that set the variable to their own provider name.
pub fn timings_enabled(ci: Option<&str>, opt_in: Option<&str>) -> bool {
    if let Some(value) = opt_in.filter(|value| !value.trim().is_empty()) {
        return affirmative(value);
    }
    ci.is_none_or(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "no" | "off"
        )
    })
}

pub(crate) fn timings_enabled_from_env() -> bool {
    let ci = std::env::var("CI");
    let opt_in = std::env::var("AETHYME_ENV_TIMINGS");
    if matches!(opt_in, Err(std::env::VarError::NotUnicode(_))) {
        return false;
    }
    let ci = match ci.as_deref() {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => Some("1"),
    };
    timings_enabled(ci, opt_in.as_deref().ok())
}
