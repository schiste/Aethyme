//! No payload values or command arguments may become labels.
pub fn surface(command: &str) -> &'static str {
    match command {
        "graph.refresh" | "graph.materialize" => "graph_updates",
        "task.context" | "graph.pack" => "context",
        _ => match command.split('.').next() {
            Some("explore" | "query" | "graph") => "discovery",
            Some("build" | "index" | "main-graph") => "indexing",
            Some("task" | "context") => "context",
            Some("review" | "reviews") => "reviews",
            Some("facts" | "analyze" | "proof" | "evidence") => "evidence",
            Some("gc" | "cleanup" | "reclaim") => "cleanup",
            Some("knowledge" | "hook" | "delivery" | "send" | "console") => "client_delivery",
            Some(
                "status" | "start" | "sync" | "advance" | "submit" | "push" | "finish" | "leases"
                | "agents" | "prepare" | "commit" | "exec" | "git" | "gh",
            ) => "coordination",
            _ => "unknown",
        },
    }
}

pub fn terminal(outcome: &str, reason: &str) -> &'static str {
    match (outcome, reason) {
        ("interrupted" | "cancelled", _) => "cancellation",
        ("timeout", _) | (_, "git_timed_out" | "timeout" | "timed_out") => "timeout",
        ("succeeded", _) => "success",
        ("skipped", _) => "skip",
        ("partial", _) => "partial",
        ("refused", _) => "refusal",
        ("crash", _) => "crash",
        ("failed" | "environment_failure", _) => "failure",
        _ => "unknown",
    }
}

#[derive(Debug, PartialEq)]
pub struct Counts {
    pub expected: usize,
    pub observed: usize,
    pub open: usize,
}

// One start + terminal per invocation. At least one measured work phase
// is independently required on slow paths. Never infer closure on a crash.
pub fn counts(ms: u64, terminal: &str, work_phase: bool, open: usize) -> Counts {
    let required = ms >= 10 && terminal != "skip";
    Counts {
        expected: 2 + 2 * usize::from(required),
        observed: 1 + usize::from(terminal != "crash") + 2 * usize::from(required && work_phase),
        open: open.saturating_add(usize::from(terminal == "crash")),
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
