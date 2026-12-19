//! Informational diagnostics. The K5 candidate gate remains authoritative.
use super::SessionOperationContext;

pub(super) fn check(context: &SessionOperationContext) {
    let _span = crate::phase_telemetry::span("knowledge_maintenance");
    match report(context) {
        Some(result) => {
            if result["pending"].as_u64().unwrap_or_default() > 0 {
                eprintln!(
                    "Knowledge review pending. Check source, acceptance evidence and decision authority before publication."
                );
            }
            crate::phase_telemetry::attach(
                "knowledge_maintenance",
                serde_json::json!({"pending":result["pending"],"changed":result["changed"],"justified_noop":result["justified_noop"]}),
            );
        }
        None => eprintln!(
            "Knowledge review unavailable. Verify the pinned candidate and run the obligations check."
        ),
    }
}

fn report(context: &SessionOperationContext) -> Option<serde_json::Value> {
    let store = crate::BrokerStore::open_snapshot_in_repo(&context.main_root).ok()?;
    let session = store.session(context.session_id).ok()?;
    let root = std::path::Path::new(&session.worktree_path);
    let git = crate::GitRepo::discover(root).ok()?;
    if git.current_branch().ok()? != session.branch {
        return None;
    }
    let changed = git.changed_files(session.diff_base.as_deref()?).ok()?;
    aethyme_engine::explore::knowledge::maintenance::review(root, &changed, None).ok()
}
