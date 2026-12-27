use super::*;

/// Plan, and with `apply` write, every file.
pub fn run(
    wiring: &Wiring,
    files: &Files,
    agent: Option<&str>,
    apply: bool,
    backup_dir: &Path,
) -> Report {
    let _span = crate::phase_telemetry::span("mcp_front_door_wiring");
    let mut results = Vec::new();
    for (kind, target) in targets(files, agent) {
        results.push(process(
            kind,
            &target,
            wiring,
            apply,
            backup_dir,
            &files.locations,
        ));
    }
    let changed = results
        .iter()
        .flat_map(|file| &file.changes)
        .filter(|change| matches!(change.state, "would_change" | "changed"))
        .count();
    Report {
        schema: SCHEMA,
        mode: if apply { "apply" } else { "check" },
        port: wiring.port,
        token_delivery: if wiring.literal_token.is_some() {
            "literal"
        } else {
            "env"
        },
        token_file: None,
        files: results,
        changed,
    }
}

pub(super) fn empty(
    kind: FileKind,
    target: &Target,
    state: &'static str,
    detail: Option<String>,
) -> FileResult {
    FileResult {
        agent: kind.agent(),
        file: target.path.clone(),
        state,
        detail,
        changes: Vec::new(),
        backup: None,
        diff: String::new(),
    }
}
