//! Notifying the user.

use super::*;

/// The notification text: one line, the free space and the largest
/// consumers by name.
pub fn notification_text(free_bytes: Option<u64>, top: &[(String, u64)]) -> String {
    let gib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    let free = free_bytes.map_or("unknown".to_string(), |bytes| {
        format!("{:.1} GB", gib(bytes))
    });
    let largest: Vec<String> = top
        .iter()
        .take(3)
        .map(|(name, bytes)| format!("{name} {:.1} GB", gib(*bytes)))
        .collect();
    let mut text = format!("Only {free} free after cleanup.");
    if !largest.is_empty() {
        text.push_str(&format!(" Largest: {}.", largest.join(", ")));
    }
    text.push_str(" See: aethyme storage janitor status");
    text
}

/// AppleScript string literal: quotes and backslashes escaped, control
/// characters dropped.
pub fn applescript_string(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars().filter(|c| !c.is_control()) {
        if matches!(character, '"' | '\\') {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    quoted.push('"');
    quoted
}

/// Best-effort desktop notification through `osascript` (a LaunchAgent runs
/// in the GUI session), bounded to 10 seconds. True when it was shown.
pub fn notify(text: &str) -> bool {
    notify_titled("Disk almost full", text)
}

/// [`notify`] under another title.
pub(crate) fn notify_titled(title: &str, text: &str) -> bool {
    use crate::bounded_output::{LimitedOutput, output_limited};
    let _span = crate::phase_telemetry::span("host_janitor_notify");
    let script = format!(
        "display notification {} with title {}",
        applescript_string(text),
        applescript_string(title)
    );
    matches!(
        output_limited(
            Command::new("/usr/bin/osascript").args(["-e", &script]),
            Duration::from_secs(10),
            16 * 1024,
        ),
        Ok(LimitedOutput::Completed(output)) if output.status.success()
    )
}
