//! Resolve hook sampling and explicit command measurement from one setting.

use std::ffi::OsStr;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OutputMode {
    Disabled,
    SampleHooks,
    Full,
}

fn parse(value: Option<&OsStr>) -> OutputMode {
    match value {
        None => OutputMode::SampleHooks,
        Some(value) if value.is_empty() => OutputMode::SampleHooks,
        Some(value) if value.to_str().is_some_and(super::affirmative) => OutputMode::Full,
        Some(_) => OutputMode::Disabled,
    }
}

pub(crate) fn output_mode() -> OutputMode {
    parse(std::env::var_os("AETHYME_MEASURE_OUTPUT").as_deref())
}

#[test]
fn sampling_requires_the_default_setting() {
    assert_eq!(parse(None), OutputMode::SampleHooks);
    assert_eq!(parse(Some(OsStr::new(""))), OutputMode::SampleHooks);
    for value in ["0", "false", " OFF ", "no", "  ", "unknown"] {
        assert_eq!(parse(Some(OsStr::new(value))), OutputMode::Disabled);
    }
    for value in ["1", " true ", "ON", "yes"] {
        assert_eq!(parse(Some(OsStr::new(value))), OutputMode::Full);
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(
            parse(Some(OsStr::from_bytes(&[0xff]))),
            OutputMode::Disabled
        );
    }
}

#[test]
fn hooks_use_the_configured_mode() {
    for source in [
        include_str!("../agent_hook.rs"),
        include_str!("../cli/telemetry/hook_sample.rs"),
    ] {
        assert!(!source.contains("\"AETHYME_MEASURE_OUTPUT\""));
    }
}
