//! Describing why the supervisor exits.

use super::{ExitReason, SIGNALLED, SupervisorConfig};

fn signal_name(signal: i32) -> String {
    #[cfg(unix)]
    {
        match signal {
            libc::SIGTERM => return "SIGTERM".into(),
            libc::SIGINT => return "SIGINT".into(),
            libc::SIGHUP => return "SIGHUP".into(),
            _ => {}
        }
    }
    format!("signal {signal}")
}

/// Why the supervisor exited, as written to its log and exit record.
pub(super) fn describe_exit(reason: ExitReason, config: &SupervisorConfig) -> String {
    match reason {
        ExitReason::AlreadyRunning => "another supervisor is running".into(),
        ExitReason::Linger => format!(
            "idle linger elapsed ({}s with nothing to supervise)",
            config.linger.as_secs()
        ),
        ExitReason::Stopped => "stopped".into(),
        ExitReason::Signal => signal_name(SIGNALLED.load(std::sync::atomic::Ordering::Relaxed)),
        ExitReason::Replaced => "the executable was replaced; a successor takes over".into(),
    }
}
