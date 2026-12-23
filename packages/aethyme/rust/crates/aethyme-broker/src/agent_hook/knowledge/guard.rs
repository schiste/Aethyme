//! Knowledge questions are the owner's to answer. The owner's `!` commands run
//! without a tool call, so a pre-tool event is always the agent's.
use crate::primary_checkout::shell_reading::{Word, segments};
use serde_json::Value;

/// Why this tool call is refused, when it would answer for the owner.
pub(crate) fn answers_for_owner(event: &Value) -> Option<String> {
    if !matches!(
        event["tool_name"].as_str(),
        Some("Bash" | "PowerShell" | "Monitor")
    ) {
        return None;
    }
    let command = event["tool_input"]["command"].as_str()?;
    if !command.contains("knowledge") || !answers(command, 0) {
        return None;
    }
    crate::phase_telemetry::add("hook_knowledge_answer_refused", std::time::Duration::ZERO);
    Some(
        "Only the user may answer a knowledge question. Show them the question, your recommendation and this command to enter themselves, starting with `!`. Do not run it another way."
            .into(),
    )
}

/// Whether a simple command runs `aethyme knowledge approve|reject`, also
/// behind a launcher or inside `sh -c`. This stops a mistake, not an attacker.
fn answers(command: &str, depth: usize) -> bool {
    let is = |word: &Word, accepted: fn(&str) -> bool| word.as_deref().is_none_or(accepted);
    segments(command, None).iter().any(|segment| {
        segment.words.windows(3).any(|w| {
            is(&w[0], |s| s.rsplit('/').next() == Some("aethyme"))
                && w[1].as_deref() == Some("knowledge")
                && matches!(w[2].as_deref(), Some("approve" | "reject"))
        }) || depth < 3
            && segment.words.windows(2).any(|w| {
                let flag = w[0].as_deref().unwrap_or_default();
                flag.starts_with('-')
                    && flag.ends_with('c')
                    && w[1].as_deref().is_some_and(|s| answers(s, depth + 1))
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_may_ask_and_apply_but_never_answer() {
        let refused = |tool: &str, command: &str| {
            let event = serde_json::json!({"tool_name":tool,"tool_input":{"command":command}});
            answers_for_owner(&event).is_some()
        };
        for command in [
            "aethyme knowledge approve 1 2",
            "cd /x && aethyme-agent aethyme knowledge reject 1",
            "AETHYME_KNOWLEDGE_K6=1 '/a b/bin/aethyme' knowledge approve 1",
            "\"$AETHYME_BIN\" knowledge approve 1",
            "bash -lc 'aethyme knowledge approve 1'",
        ] {
            assert!(refused("Bash", command), "{command}");
        }
        for command in [
            "aethyme knowledge ask requirement_a_1",
            "aethyme knowledge apply",
            "git commit -m 'explain aethyme knowledge approve 1'",
            "rg 'knowledge approve' docs",
        ] {
            assert!(!refused("Bash", command), "{command}");
        }
        assert!(!refused("Read", "aethyme knowledge approve 1"));
    }
}
