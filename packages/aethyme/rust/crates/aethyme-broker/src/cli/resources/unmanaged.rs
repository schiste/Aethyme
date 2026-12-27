//! Running a console without a lease.

use super::*;

pub(in super::super) fn unmanaged_notice(json: bool, action: &str) -> Result<(), UsageError> {
    if json {
        out!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "mode": "unmanaged",
                "action": action,
                "reserved": serde_json::Value::Null,
            }))?
        );
    } else {
        out!("Console mode: unmanaged — nothing is reserved and nothing is coordinated.");
    }
    Ok(())
}

/// Unmanaged still runs the command, so a repository can opt out of
/// coordination without every operator learning a second way to start.
pub(in super::super) fn run_unmanaged_console(
    command: &[String],
    cwd: &Path,
    json: bool,
) -> Result<(), UsageError> {
    if !json {
        eprintln!("console: unmanaged mode — no lease, no port reservation");
    }
    let status = std::process::Command::new(&command[0])
        .args(&command[1..])
        .current_dir(cwd)
        .status()
        .map_err(|error| UsageError::Message(error.to_string()))?;
    // A signal-killed child reports no code; 70 keeps it distinguishable from
    // a clean exit rather than collapsing to success.
    let code = status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .unwrap_or(70);
    if code != 0 {
        return Err(UsageError::SilentExit(code));
    }
    Ok(())
}
