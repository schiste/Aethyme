//! Classifying a task.

use super::*;

pub(super) fn classify_task(normalized: &str) -> TaskKind {
    if is_config_ownership_task(normalized) {
        TaskKind::NavigateConfigOwnership
    } else if normalized.contains("explain this repo") || normalized == "explain repo" {
        TaskKind::ExplainRepo
    } else if normalized.contains("explain") && normalized.contains("component") {
        TaskKind::ExplainComponent
    } else if normalized.contains("impact") || normalized.contains("blast radius") {
        TaskKind::TraceImpact
    } else if normalized.contains("change")
        || normalized.contains("update")
        || normalized.contains("modify")
        || normalized.contains("fix")
    {
        TaskKind::ChangeSymbol
    } else {
        TaskKind::Unknown
    }
}

fn is_config_ownership_task(normalized: &str) -> bool {
    let asks_for_config = normalized.contains("manifest")
        || normalized.contains("config")
        || normalized.contains("configuration")
        || normalized.contains("project");
    let asks_for_entrypoint = normalized.contains("entrypoint") || normalized.contains("main code");
    let asks_for_ownership = normalized.contains("manage")
        || normalized.contains("managed")
        || normalized.contains("controls")
        || normalized.contains("owns")
        || normalized.contains("owner")
        || normalized.contains("top-level area");

    asks_for_config && (asks_for_entrypoint || asks_for_ownership)
}

impl TaskKind {
    pub fn is_explain_repo(&self) -> bool {
        matches!(self, Self::ExplainRepo)
    }

    pub fn is_change_task(&self) -> bool {
        matches!(self, Self::ChangeSymbol | Self::TraceImpact)
    }
}
