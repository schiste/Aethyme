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
    // The hook is a module tree: every file in it is read, so a child cannot
    // grow its own reading of the variable unnoticed.
    let source_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut pending = vec![
        source_dir.join("agent_hook.rs"),
        source_dir.join("agent_hook"),
        source_dir.join("cli/telemetry/hook_sample.rs"),
    ];
    while let Some(path) = pending.pop() {
        if path.is_dir() {
            for entry in std::fs::read_dir(&path).expect("hook source directory") {
                pending.push(entry.expect("hook source entry").path());
            }
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("hook source file");
        assert!(
            !source.contains("\"AETHYME_MEASURE_OUTPUT\""),
            "{}",
            path.display()
        );
    }
}
