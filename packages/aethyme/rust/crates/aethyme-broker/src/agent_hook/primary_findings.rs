//! What a pre-tool event would do to a primary checkout.

use super::*;

/// What a pre-tool event would do to a primary checkout.
#[derive(Default)]
pub(super) struct PrimaryFindings {
    edits: Vec<crate::primary_checkout::PrimaryEdit>,
    history: Vec<crate::primary_checkout::PrimaryHistoryWrite>,
}

impl PrimaryFindings {
    pub(super) fn is_empty(&self) -> bool {
        self.edits.is_empty() && self.history.is_empty()
    }
}

pub(super) fn primary_checkout_findings(
    event_json: &serde_json::Value,
    cwd: &std::path::Path,
    targets: &[std::path::PathBuf],
) -> PrimaryFindings {
    let history = if event_json.get("tool_name").and_then(|tool| tool.as_str()) == Some("Bash")
        && let Some(command) = event_json
            .get("tool_input")
            .and_then(|input| input.get("command"))
            .and_then(|command| command.as_str())
    {
        let at = event_json
            .get("cwd")
            .and_then(|cwd| cwd.as_str())
            .map_or_else(|| cwd.to_path_buf(), std::path::PathBuf::from);
        crate::primary_checkout::primary_history_writes(command, &at)
    } else {
        Vec::new()
    };
    PrimaryFindings {
        edits: crate::primary_checkout::primary_edits(targets),
        history,
    }
}

/// Warn about edits and history writes in a primary checkout, unless a live
/// session was adopted on that checkout. One snapshot read of the session
/// table per distinct checkout; the broker already open serves its own.
pub(super) fn primary_checkout_warning(
    broker: &Broker,
    findings: &PrimaryFindings,
) -> Option<String> {
    if findings.is_empty() {
        return None;
    }
    let _span = crate::phase_telemetry::span("hook_primary_checkout_sessions");
    let mut adopted_cache: Vec<(std::path::PathBuf, bool)> = Vec::new();
    let mut adopted = |root: &std::path::Path| -> bool {
        if let Some((_, known)) = adopted_cache.iter().find(|(cached, _)| cached == root) {
            return *known;
        }
        let canonical_main = std::fs::canonicalize(broker.main_root())
            .unwrap_or_else(|_| broker.main_root().to_path_buf());
        let sessions = if canonical_main == root {
            broker.store_ref().live_sessions().unwrap_or_default()
        } else {
            // A target in another enrolled repository than the hook's own.
            Broker::open_snapshot(root)
                .ok()
                .and_then(|other| other.store_ref().live_sessions().ok())
                .unwrap_or_default()
        };
        let known = crate::primary_checkout::adopted_on(&sessions, root);
        adopted_cache.push((root.to_path_buf(), known));
        known
    };
    let edits: Vec<_> = findings
        .edits
        .iter()
        .filter(|edit| !adopted(&edit.root))
        .cloned()
        .collect();
    let history: Vec<_> = findings
        .history
        .iter()
        .filter(|write| !adopted(&write.root))
        .cloned()
        .collect();
    let mut parts = Vec::new();
    if !history.is_empty() {
        crate::phase_telemetry::add("primary_checkout_commit_warned", std::time::Duration::ZERO);
        parts.push(crate::primary_checkout::render_history_warning(&history));
    }
    if !edits.is_empty() {
        crate::phase_telemetry::add("primary_checkout_edit_warned", std::time::Duration::ZERO);
        parts.push(crate::primary_checkout::render_edit_warning(&edits));
    }
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}
