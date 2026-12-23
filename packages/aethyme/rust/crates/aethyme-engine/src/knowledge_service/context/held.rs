//! One automatic selection, with what became of records already delivered.
//! Callers check `enabled` first.
use super::*;

/// The public view for `intent`, then the present form of each record in
/// `held` and the count of records dropped as too weak a match.
pub fn collect(root: &Path, intent: &str, held: &[String]) -> (Value, Value) {
    let _span = crate::phase_spans::span("knowledge_task_context");
    let request = intent.chars().take(500).collect::<String>();
    let companion = companion::select(root);
    let root = companion.as_deref().unwrap_or(root);
    match crate::explore::knowledge::automatic(root, &request, held) {
        Ok(mut result) => {
            let known =
                json!({"held":result["held"].take(),"weak_dropped":result["weak_dropped"].take()});
            (bounded(&result), known)
        }
        Err(_) => (
            json!({"status":"unavailable","untrusted_evidence":[],"bytes":0,"safe_to_use_as_answer":false}),
            json!({}),
        ),
    }
}
