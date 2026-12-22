use super::*;

/// Pass the owner's own message to the approval ledger. Works from the main
/// checkout too, where an agent often stays while its session has a worktree.
pub(crate) fn answer(broker: &Broker, event: &Value) -> Option<String> {
    if std::env::var("AETHYME_KNOWLEDGE_K6").as_deref() != Ok("1") || event["cancelled"] == true {
        return None;
    }
    let prompt = event["prompt"].as_str()?;
    aethyme_engine::knowledge_service::written::answer(&broker.main_root().join(".git"), prompt)
}
