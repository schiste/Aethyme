//! Durations, positions and truncation as text.

use super::*;

/// `2m05s`, `45s`.
pub(crate) fn duration_label(ms: i64) -> String {
    let seconds = ms.max(0) / 1000;
    if seconds >= 60 {
        format!("{}m{:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{seconds}s")
    }
}

/// One line saying where a waiting submit stands, for stderr and status.
pub(crate) fn describe_position(position: &WaitPosition) -> String {
    let mut line = format!(
        "position {} of {} waiting",
        position.position, position.waiting
    );
    if !position.holders.is_empty() {
        let holders = position
            .holders
            .iter()
            .map(|holder| {
                let mut text = format!(
                    "session {} (verifying for {}",
                    holder.session_id,
                    duration_label(holder.held_for_ms)
                );
                if !holder.last_progress.is_empty() {
                    text.push_str(", last: ");
                    text.push_str(&holder.last_progress);
                }
                text.push(')');
                text
            })
            .collect::<Vec<_>>()
            .join("; ");
        line.push_str(", slots held by ");
        line.push_str(&holders);
    }
    line
}

pub(super) fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out = text.chars().take(max).collect::<String>();
    out.push('…');
    out
}
