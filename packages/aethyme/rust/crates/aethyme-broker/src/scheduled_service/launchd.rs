#[cfg(target_os = "macos")]
use std::io;

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Observation {
    Success,
    Refused,
    Unknown,
}

/// Whether launchd has a label loaded, as `launchctl print` answers:
/// exit 0 is loaded, exit 113 ("could not find service") is not loaded,
/// and anything else (another exit, a timeout) proves nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) enum LabelState {
    Loaded,
    NotLoaded,
    Unknown,
}

/// What one `launchctl print <domain>/<label>` answered: exit 0 is
/// loaded, exit 113 ("could not find service") is not loaded, and any
/// other exit, or no exit at all (`None`: a timeout or output limit),
/// proves nothing.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn print_exit_state(exit: Option<i32>) -> LabelState {
    match exit {
        Some(0) => LabelState::Loaded,
        Some(113) => LabelState::NotLoaded,
        _ => LabelState::Unknown,
    }
}

/// One label's state from its answers in both per-user domains: loaded
/// in either is loaded, not loaded needs both to say not found, and
/// anything else is unknown.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn combine_domains(gui: LabelState, user: LabelState) -> LabelState {
    match (gui, user) {
        (LabelState::Loaded, _) | (_, LabelState::Loaded) => LabelState::Loaded,
        (LabelState::NotLoaded, LabelState::NotLoaded) => LabelState::NotLoaded,
        _ => LabelState::Unknown,
    }
}

/// Ask launchd whether `<label>` is loaded in `gui/<uid>` or
/// `user/<uid>`: a job bootstrapped into either domain runs.
#[cfg(target_os = "macos")]
pub(crate) fn label_state(uid: u32, label: &str) -> io::Result<LabelState> {
    use crate::bounded_output::{LimitedOutput, output_limited};
    use std::process::Command;
    use std::time::Duration;
    let _span = crate::phase_telemetry::span("launchd_label_state");
    let ask = |domain: &str| -> io::Result<LabelState> {
        let output = output_limited(
            Command::new("/bin/launchctl").args(["print", &format!("{domain}/{uid}/{label}")]),
            Duration::from_secs(10),
            64 * 1024,
        )?;
        Ok(print_exit_state(match output {
            LimitedOutput::Completed(output) => output.status.code(),
            _ => None,
        }))
    };
    let gui = ask("gui")?;
    if gui == LabelState::Loaded {
        return Ok(gui);
    }
    Ok(combine_domains(gui, ask("user")?))
}

#[cfg(target_os = "macos")]
pub(crate) fn launchctl(args: &[String]) -> io::Result<Observation> {
    use crate::bounded_output::{LimitedOutput, output_limited};
    use std::process::Command;
    use std::time::Duration;
    let output = output_limited(
        Command::new("/bin/launchctl").args(args),
        Duration::from_secs(10),
        64 * 1024,
    )?;
    Ok(match output {
        LimitedOutput::Completed(output) if output.status.success() => Observation::Success,
        LimitedOutput::Completed(_) => Observation::Refused,
        LimitedOutput::Deadline | LimitedOutput::OutputLimit => Observation::Unknown,
    })
}
