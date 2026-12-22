//! Informational diagnostics. The K5 candidate gate remains authoritative.
use super::SessionOperationContext;
mod packet;
mod question;

pub(super) fn check(context: &SessionOperationContext) {
    let _span = crate::phase_telemetry::span("knowledge_maintenance");
    question::suggest(context);
    match report(context) {
        Some(result) => {
            let saved = packet::persist(context, &result);
            if !saved {
                eprintln!(
                    "Current knowledge review could not be saved. Ignore any earlier packet."
                );
            }
            if result["pending"].as_u64().unwrap_or_default() > 0 {
                eprintln!("{}", advice(&result));
                if saved {
                    eprintln!(
                        "Open knowledge-review.json in session scratch for the pinned review list."
                    );
                }
            }
            crate::phase_telemetry::attach(
                "knowledge_maintenance",
                serde_json::json!({"packet_written":saved,"passages":result["passages"],"pending":result["pending"],"changed":result["changed"],"unclassified":result["unclassified"],"justified_noop":result["justified_noop"]}),
            );
        }
        None => {
            let _ = packet::persist(
                context,
                &serde_json::json!({"status":"unavailable","publication_authorized":false}),
            );
            eprintln!(
                "Knowledge review unavailable. Verify the pinned candidate and run the obligations check."
            );
        }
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
    aethyme_engine::explore::knowledge::maintenance::review_checkout(root, &changed).ok()
}

fn advice(result: &serde_json::Value) -> String {
    let Some((id, decision)) = result["review"]
        .as_object()
        .and_then(|map| map.iter().next())
    else {
        return "Knowledge review has no mapped public claim. Check documentation, terminology, evidence and durable decisions. Record a reason if no update applies.".into();
    };
    let instruction = match decision.as_str() {
        Some("record_discrepancy") => "Record the disagreement between implementation and intent.",
        Some("propose_update") => "Propose a draft if the claim has changed.",
        _ => "Ask the responsible owner to review the authoritative claim.",
    };
    let frame = serde_json::json!({"schema_version":1,"operation":"review","request":id,"revision":result["revision"]});
    format!(
        "{} knowledge review item(s) pending. {instruction} Inspect the first via aethyme knowledge request with this JSON on stdin in the session worktree.\n{frame}",
        result["pending"].as_u64().unwrap_or_default()
    )
}

#[test]
fn advisory_routes_to_a_pinned_read_without_revealing_the_change() {
    let result = serde_json::json!({"pending":2,"revision":"abc","review":{"id":"record_discrepancy","other":"human_review"},"secret":"private"});
    let text = advice(&result);
    assert!(text.contains("disagreement"));
    assert!(!text.contains("private"));
    let req: serde_json::Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    assert_eq!(
        req,
        serde_json::json!({"schema_version":1,"operation":"review","request":"id","revision":"abc"})
    );
    assert!(advice(&serde_json::json!({"unclassified":true})).contains("no mapped"));
}
