//! The output and PATH hints of a failed push.

use super::*;

pub(super) const PRE_PUSH_PATH_HINT: &str = "Hint: the pre-push hook could not find a required executable. Git hooks inherit the PATH of the aethyme process; ensure it includes the hook's toolchain (interactive shell startup files are not loaded), then retry.";

/// The PATH hint, when a refused push reports a missing executable. Only a
/// failed push qualifies: the same failure text is shared by every coordinated
/// git and gh operation, and gh's `HTTP 404: Not Found` would otherwise read
/// as a hook that could not find its toolchain.
pub(crate) fn missing_executable_path_hint(stdout: &str, stderr: &str) -> Option<&'static str> {
    let output = format!("{stdout}\n{stderr}").to_ascii_lowercase();
    let refused_push =
        output.contains("failed to push some refs") || output.contains("pre-push hook");
    if !refused_push {
        return None;
    }
    [
        "command not found",
        ": not found",
        "no such file or directory",
        "executable file not found",
        "not recognized as an internal or external command",
    ]
    .iter()
    .any(|marker| output.contains(marker))
    .then_some(PRE_PUSH_PATH_HINT)
}

pub(crate) fn with_pre_push_path_hint(reason: &str) -> String {
    if reason.contains("pre-push hook refused this push")
        && missing_executable_path_hint("", reason).is_some()
        && !reason.contains(PRE_PUSH_PATH_HINT)
    {
        format!("{reason}\n{PRE_PUSH_PATH_HINT}")
    } else {
        reason.to_string()
    }
}

pub(super) fn push_failure_output(
    stdout: &str,
    stderr: &str,
    stdout_truncated: bool,
    stderr_truncated: bool,
) -> String {
    const MAX_LINES_PER_STREAM: usize = 3;
    const MAX_CHARS_PER_LINE: usize = 400;

    fn tail(text: &str) -> Option<String> {
        let mut lines = Vec::new();
        for line in text.lines() {
            if let Some(line) = crate::text_redaction::failure_message(line, MAX_CHARS_PER_LINE) {
                if lines.len() == MAX_LINES_PER_STREAM {
                    lines.remove(0);
                }
                lines.push(line);
            }
        }
        (!lines.is_empty()).then(|| lines.join(" | "))
    }

    let mut details = Vec::new();
    if !stdout_truncated && let Some(stdout) = tail(stdout) {
        details.push(format!("push stdout: {stdout}"));
    }
    if !stderr_truncated && let Some(stderr) = tail(stderr) {
        details.push(format!("push stderr: {stderr}"));
    }
    if stdout_truncated {
        details.push("push stdout was truncated after the broker capture limit".into());
    }
    if stderr_truncated {
        details.push("push stderr was truncated after the broker capture limit".into());
    }
    if !stdout_truncated
        && !stderr_truncated
        && let Some(hint) = missing_executable_path_hint(stdout, stderr)
    {
        details.push(hint.to_string());
    }
    details.join("\n")
}
