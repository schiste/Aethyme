//! Choosing the exec mode and timeout.

use super::*;

/// Select a deadline only for supervised execution. Legacy mode keeps its
/// existing behavior unless the caller explicitly asked for a timeout, in
/// which case refusing is safer than promising a bound it cannot enforce.
pub(crate) fn select_guarded_exec_timeout(
    mode: &GenericExecMode,
    requested: Option<std::time::Duration>,
) -> Result<Option<std::time::Duration>, String> {
    match (mode, requested) {
        (GenericExecMode::Supervised, Some(timeout)) => Ok(Some(timeout)),
        (GenericExecMode::Supervised, None) => Ok(Some(DEFAULT_GUARDED_EXEC_TIMEOUT)),
        (GenericExecMode::Legacy(_), None) => Ok(None),
        (GenericExecMode::Legacy(reason), Some(_)) => Err(reason.clone()),
    }
}

pub(super) fn select_generic_exec_mode(
    supported_platform: bool,
    controlling_terminal: Result<bool, String>,
) -> GenericExecMode {
    if !supported_platform {
        return GenericExecMode::Legacy(
            "process-group supervision supports only macOS and Linux".into(),
        );
    }
    match controlling_terminal {
        Ok(false) => GenericExecMode::Supervised,
        Ok(true) => GenericExecMode::Legacy("a controlling terminal is available".into()),
        Err(reason) => GenericExecMode::Legacy(format!(
            "could not determine whether a controlling terminal is available: {reason}"
        )),
    }
}

#[cfg(unix)]
pub(crate) fn generic_exec_mode() -> GenericExecMode {
    let supported_platform = cfg!(any(target_os = "linux", target_os = "macos"));
    if !supported_platform {
        return select_generic_exec_mode(false, Ok(false));
    }
    let controlling_terminal = match std::fs::File::open("/dev/tty") {
        Ok(_) => Ok(true),
        Err(error) if error.raw_os_error() == Some(libc::ENXIO) => Ok(false),
        Err(error) => Err(error.to_string()),
    };
    select_generic_exec_mode(supported_platform, controlling_terminal)
}

#[cfg(not(unix))]
pub(crate) fn generic_exec_mode() -> GenericExecMode {
    select_generic_exec_mode(
        false,
        Err("controlling-terminal probe is unavailable".into()),
    )
}
