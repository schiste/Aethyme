use super::SessionOperationContext;

/// At session closing, name the changed rules the owner has not been asked about.
pub(super) fn suggest(context: &SessionOperationContext) {
    let _span = crate::phase_telemetry::span("knowledge_question_due");
    let ids = due(context).unwrap_or_default();
    crate::phase_telemetry::attach(
        "knowledge_question",
        serde_json::json!({"schema_version":1,"due":ids.len()}),
    );
    if !ids.is_empty() {
        eprintln!(
            "{} changed rule(s) have not been shown to the user. Run `aethyme knowledge ask {}` in the session worktree and show them its message with your recommendation. This does not block the submission.",
            ids.len(),
            ids.join(" ")
        );
    }
}

fn due(context: &SessionOperationContext) -> Option<Vec<String>> {
    let store = crate::BrokerStore::open_snapshot_in_repo(&context.main_root).ok()?;
    let session = store.session(context.session_id).ok()?;
    let root = std::path::Path::new(&session.worktree_path);
    let git = crate::GitRepo::discover(root).ok()?;
    let changed = git.changed_files(session.diff_base.as_deref()?).ok()?;
    let common = git.git_common_dir().ok()?;
    aethyme_engine::knowledge_service::written::due(root, &common, &changed)
}
