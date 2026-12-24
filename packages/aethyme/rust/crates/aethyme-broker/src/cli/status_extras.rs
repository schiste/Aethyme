//! What `broker status` adds around its two documents: the `form` marker, the
//! advice-evidence cap shared by both forms, and the `--session` block.

use serde_json::{Value, json};

mod evidence_cap;
mod session_view;

pub(crate) use evidence_cap::cap_document_advice_evidence;
pub(crate) use session_view::render_routine_session;
pub(crate) use session_view::routine_session_block;

/// Largest serialized `evidence` one advice entry may carry before it is cut
/// to a count, its first items and the command that prints the rest.
pub(super) const EVIDENCE_CAP_BYTES: usize = 8 * 1024;

/// Budget for the items kept from a truncated `evidence` list.
const KEPT_EVIDENCE_BYTES: usize = 4 * 1024;

/// Most items kept from a truncated `evidence` list.
const KEPT_EVIDENCE_ITEMS: usize = 20;

/// Longest single evidence item kept from a truncated list.
const KEPT_ITEM_BYTES: usize = 1024;

/// Unset (or anything but an off value), the cap applies.
const EVIDENCE_CAP_ENV: &str = "AETHYME_STATUS_EVIDENCE_CAP";

/// The command that prints every evidence item the cap left out.
pub(super) const UNCAPPED_EVIDENCE_COMMAND: &str =
    "AETHYME_STATUS_EVIDENCE_CAP=off aethyme broker status --full --json";

/// The one-line pointer compact JSON carries to the full document.
pub(super) const COMPACT_HINT: &str = "Compact form (the default). For repository-wide evidence run `aethyme broker status --full --json` without --session.";

fn evidence_cap_enabled() -> bool {
    std::env::var_os(EVIDENCE_CAP_ENV).is_none_or(|value| {
        let value = value.to_string_lossy().to_ascii_lowercase();
        !matches!(value.as_str(), "off" | "0" | "false" | "no")
    })
}

/// The facts the session block's `next_action` is decided from.
pub(super) struct NextActionFacts {
    pub(super) session_id: i64,
    pub(super) closed: bool,
    pub(super) blocker_command: Option<String>,
    pub(super) preparation_command: Option<String>,
    pub(super) unpushed_commits: Option<u32>,
    pub(super) pr_recorded: bool,
    pub(super) push_enabled: bool,
    pub(super) inspect_worktree: String,
    pub(super) untouched_branch: bool,
}

/// One exact command and why, in priority order: a closed session, a
/// blocker, missing preparation, unpushed commits, then the PR lifecycle.
pub(super) fn next_action(facts: NextActionFacts) -> Value {
    let id = facts.session_id;
    let (command, reason) = if facts.closed {
        (
            format!("aethyme broker advanced handoff --session {id}"),
            "the session is closed",
        )
    } else if let Some(command) = facts.blocker_command {
        (command, "a blocker names this session")
    } else if let Some(command) = facts.preparation_command {
        (command, "the worktree's dependencies are not prepared")
    } else if facts.untouched_branch && !facts.pr_recorded {
        (
            facts.inspect_worktree,
            "inspect worktree changes before committing",
        )
    } else if !facts.push_enabled {
        (
            format!("aethyme broker submit --session {id}"),
            "validate the committed session head under the repository's delivery policy",
        )
    } else if facts.unpushed_commits.is_some_and(|count| count > 0) {
        if facts.pr_recorded {
            (
                format!("aethyme broker push --session {id}"),
                "commits exist only on this machine",
            )
        } else {
            (
                format!("aethyme broker push --session {id} --pr"),
                "commits exist only on this machine and no pull request is recorded",
            )
        }
    } else if facts.unpushed_commits.is_none() {
        (
            format!("aethyme broker push --session {id} --plan"),
            "the branch could not be compared with its remote",
        )
    } else if facts.pr_recorded {
        (
            format!("aethyme broker submit --session {id}"),
            "everything is pushed and a pull request is recorded",
        )
    } else {
        (
            format!("aethyme broker push --session {id} --pr"),
            "everything is pushed but no pull request is recorded",
        )
    };
    json!({"command": command, "reason": reason})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn advice_with(evidence: Vec<String>) -> Value {
        json!({
            "id": "storage.over-budget",
            "severity": "notice",
            "summary": "1 storage budget(s) exceeded",
            "evidence": evidence,
            "commands": ["aethyme storage status"],
        })
    }

    #[test]
    fn evidence_under_the_cap_is_unchanged() {
        let mut document = json!({"advice": [advice_with(vec!["small".into(); 10])]});
        let before = document.clone();
        assert_eq!(cap_document_advice_evidence(&mut document), 0);
        assert_eq!(document, before);
    }

    #[test]
    fn evidence_over_the_cap_keeps_a_count_the_first_items_and_a_command() {
        let items: Vec<String> = (0..5_000)
            .map(|index| format!("recovery archive {index:05} holds unlanded work and is kept"))
            .collect();
        let mut document = json!({
            "advice": [advice_with(items.clone())],
            "session": {"advice": [advice_with(items)]},
        });
        assert_eq!(cap_document_advice_evidence(&mut document), 2);
        for entry in [&document["advice"][0], &document["session"]["advice"][0]] {
            let evidence = entry["evidence"].as_array().unwrap();
            assert!(!evidence.is_empty() && evidence.len() <= KEPT_EVIDENCE_ITEMS);
            assert_eq!(
                evidence[0],
                "recovery archive 00000 holds unlanded work and is kept"
            );
            assert!(serde_json::to_vec(evidence).unwrap().len() <= EVIDENCE_CAP_BYTES);
            let truncation = &entry["evidence_truncation"];
            assert_eq!(truncation["truncated"], true);
            assert_eq!(truncation["count"], 5_000);
            assert_eq!(truncation["shown"], evidence.len());
            assert_eq!(truncation["omitted"], 5_000 - evidence.len());
            assert_eq!(truncation["command"], UNCAPPED_EVIDENCE_COMMAND);
            // The other fields keep their names and values.
            assert_eq!(entry["commands"][0], "aethyme storage status");
        }
    }

    #[test]
    fn one_oversized_item_is_cut_on_a_character_boundary() {
        let huge = "é".repeat(10_000);
        let mut document = json!({"advice": [advice_with(vec![huge])]});
        assert_eq!(cap_document_advice_evidence(&mut document), 1);
        let kept = document["advice"][0]["evidence"][0].as_str().unwrap();
        assert!(kept.len() < KEPT_ITEM_BYTES + 64);
        assert!(kept.ends_with("(20000 bytes)"));
        assert_eq!(document["advice"][0]["evidence_truncation"]["shown"], 1);
    }

    fn facts() -> NextActionFacts {
        NextActionFacts {
            session_id: 7,
            closed: false,
            blocker_command: None,
            preparation_command: None,
            unpushed_commits: Some(0),
            pr_recorded: true,
            push_enabled: true,
            inspect_worktree: "git -C /fixture status --short".into(),
            untouched_branch: false,
        }
    }

    #[test]
    fn next_action_is_one_exact_command_in_priority_order() {
        let command = |facts| next_action(facts)["command"].as_str().unwrap().to_string();
        assert_eq!(
            command(NextActionFacts {
                closed: true,
                blocker_command: Some("aethyme broker unblock op:1".into()),
                ..facts()
            }),
            "aethyme broker advanced handoff --session 7"
        );
        assert_eq!(
            command(NextActionFacts {
                blocker_command: Some("aethyme broker unblock op:1".into()),
                preparation_command: Some("aethyme broker submit prepare --session 7".into()),
                ..facts()
            }),
            "aethyme broker unblock op:1"
        );
        assert_eq!(
            command(NextActionFacts {
                preparation_command: Some("aethyme broker submit prepare --session 7".into()),
                unpushed_commits: Some(2),
                ..facts()
            }),
            "aethyme broker submit prepare --session 7"
        );
        assert_eq!(
            command(NextActionFacts {
                unpushed_commits: Some(2),
                ..facts()
            }),
            "aethyme broker push --session 7"
        );
        assert_eq!(
            command(NextActionFacts {
                unpushed_commits: Some(2),
                pr_recorded: false,
                ..facts()
            }),
            "aethyme broker push --session 7 --pr"
        );
        assert_eq!(
            command(NextActionFacts {
                unpushed_commits: None,
                ..facts()
            }),
            "aethyme broker push --session 7 --plan"
        );
        assert_eq!(
            command(NextActionFacts {
                push_enabled: false,
                ..facts()
            }),
            "aethyme broker submit --session 7"
        );
        assert_eq!(command(facts()), "aethyme broker submit --session 7");
        assert_eq!(
            command(NextActionFacts {
                pr_recorded: false,
                untouched_branch: true,
                ..facts()
            }),
            "git -C /fixture status --short"
        );
    }
}
