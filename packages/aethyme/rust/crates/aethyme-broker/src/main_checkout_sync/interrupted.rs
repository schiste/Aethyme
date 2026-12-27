//! What to say about an interrupted move.

use super::*;

/// The commands that show an interrupted move, most useful first.
pub(crate) fn interrupted_commands(main_root: &Path, marker: Option<&MoveMarker>) -> Vec<String> {
    let quoted_root = crate::broker::shell_quote(&main_root.to_string_lossy());
    let quoted_marker = crate::broker::shell_quote(&marker_path(main_root).to_string_lossy());
    let mut commands = vec![
        format!("git -C {quoted_root} status --short --branch"),
        format!("git -C {quoted_root} rev-parse HEAD"),
        format!("cat {quoted_marker}"),
    ];
    if let Some(marker) = marker {
        commands.push(format!(
            "git -C {quoted_root} diff --stat {} {}",
            marker.from, marker.to
        ));
        commands.push(format!(
            "git -C {quoted_root} diff --cached --stat {}",
            marker.to
        ));
    }
    commands.push(format!(
        "once the checkout is back at one end of the move (its paths matching that commit), remove the marker: rm {quoted_marker}"
    ));
    commands
}

/// `main-checkout.interrupted`: a move's marker is present and its process is
/// gone. Reads one file.
pub(super) fn interrupted_advice(main_root: &Path) -> Option<crate::StatusAdvice> {
    let (marker, detail) = match read_marker(main_root) {
        Ok(None) => return None,
        Ok(Some(marker)) => {
            let live = marker.pid != std::process::id()
                && crate::broker::pid_alive(i64::from(marker.pid))
                && crate::clock::epoch_ms().saturating_sub(marker.started_at) < MARKER_LIVE_MS;
            if live {
                return None;
            }
            let detail = format!(
                "move of {} from {} to {} started at {} by pid {}",
                marker.branch, marker.from, marker.to, marker.started_at, marker.pid
            );
            (Some(marker), detail)
        }
        Err(error) => (None, error),
    };
    Some(crate::StatusAdvice {
        id: INTERRUPTED_ADVICE_ID,
        severity: crate::StatusAdviceSeverity::Blocked,
        reason: "a main-checkout move was interrupted; no further move starts until it is resolved",
        summary: "an interrupted main-checkout move could not be proven finished or rolled back; inspect the checkout before anything commits there".into(),
        session_id: None,
        queue_entry_id: None,
        evidence: vec![detail, format!("marker: {}", marker_path(main_root).display())],
        commands: interrupted_commands(main_root, marker.as_ref()),
    })
}
