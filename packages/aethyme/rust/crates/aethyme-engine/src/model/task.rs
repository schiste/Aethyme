mod classify;
use classify::classify_task;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskKind {
    ExplainRepo,
    ExplainComponent,
    ChangeSymbol,
    TraceImpact,
    NavigateConfigOwnership,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskInput {
    pub raw: String,
    pub normalized: String,
    pub kind: TaskKind,
}

impl TaskInput {
    pub fn new(raw: impl Into<String>, normalized: impl Into<String>, kind: TaskKind) -> Self {
        Self {
            raw: raw.into(),
            normalized: normalized.into(),
            kind,
        }
    }

    pub fn from_task_text(raw: &str) -> Self {
        let normalized = raw.to_ascii_lowercase().trim().to_string();
        let kind = classify_task(&normalized);
        Self::new(raw, normalized, kind)
    }
}

#[cfg(test)]
mod tests {
    use super::{TaskInput, TaskKind};

    #[test]
    fn classify_manifest_navigation_task() {
        let task = TaskInput::from_task_text(
            "Find the manifest that manages the main code entrypoint in the GameEngine area",
        );

        assert_eq!(task.kind, TaskKind::NavigateConfigOwnership);
    }
}
