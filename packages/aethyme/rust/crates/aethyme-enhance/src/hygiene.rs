//! Typed commit-message hygiene — byte-parity port of
//! `src/indexing/commit_hygiene.py` (default template + linter).
//!
//! The lint result is built as an ordered [`Value`] so
//! `json.dumps(result, indent=2)` byte shapes survive the port. Note the
//! Python original emits *different key orders* for the empty-message
//! result (`required_sections` before `recognized_sections`) and the
//! normal result (`recognized_sections` before `required_sections`);
//! both quirks are preserved.

use crate::pyjson::Value;

mod lint;
mod parse;
mod policy;
mod python_text;
mod template;

pub use lint::lint_commit_message;
pub use parse::commit_message_sections;
use parse::parse_sections;
use parse::parse_subject;
pub use policy::commit_policy;
use policy::known_sections;
pub use policy::COMMIT_POLICIES;
pub use policy::OPTIONAL_SECTIONS;
#[cfg(test)]
use policy::SUBJECT_ONLY_SECTIONS;
#[cfg(test)]
use policy::SUBSTANTIVE_SECTIONS;
use python_text::py_isspace;
use python_text::py_rstrip;
use python_text::py_strip;
pub use template::default_template;
use template::obj;

/// Commit-type-specific requirements shared by template generation,
/// linting, and the generated agent-guidance contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitPolicy {
    pub commit_type: &'static str,
    pub body_required: bool,
    pub required_sections: &'static [&'static str],
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pyjson;

    #[test]
    fn policy_table_covers_every_allowed_type_and_preserves_requirements() {
        assert_eq!(
            COMMIT_POLICIES
                .iter()
                .map(|policy| policy.commit_type)
                .collect::<Vec<_>>(),
            vec!["fix", "feat", "refactor", "perf", "test", "docs", "build", "chore", "revert",]
        );
        for policy in &COMMIT_POLICIES[..4] {
            assert!(policy.body_required);
            assert_eq!(policy.required_sections, SUBSTANTIVE_SECTIONS);
        }
        for policy in &COMMIT_POLICIES[4..] {
            assert!(!policy.body_required);
            assert_eq!(policy.required_sections, SUBJECT_ONLY_SECTIONS);
        }
    }

    #[test]
    fn default_template_includes_required_sections_for_fix() {
        let template = default_template("fix", "watchlist");
        assert!(template.starts_with("fix(watchlist): short summary\n"));
        assert!(template.contains("Problem:\n...\n"));
        assert!(template.contains("Decision:\n...\n"));
        assert!(template.contains("Rationale:\n...\n"));
        assert!(template.contains("Validation:\n- ...\n"));
        assert!(template.contains("Memory:\n...\n"));
    }

    #[test]
    fn default_templates_are_subject_only_for_non_substantive_types() {
        for policy in COMMIT_POLICIES
            .iter()
            .filter(|policy| !policy.body_required)
        {
            assert_eq!(
                default_template(policy.commit_type, "guide"),
                format!("{}(guide): short summary\n", policy.commit_type)
            );
        }
        // Unknown type normalizes to fix.
        assert!(default_template("nope", "s").starts_with("fix(s): short summary\n"));
    }

    #[test]
    fn lint_accepts_structured_fix() {
        let message = "fix(watchlist): mark only viewed revision as seen\n\nProblem:\nViewing a diff marked every revision as seen.\n\nDecision:\nUse the viewed revision id for seen-marking.\n\nRationale:\nSeen state is revision-scoped.\n\nValidation:\n- Added regression coverage.\n- Ran watchlist tests.\n\nMemory:\nWatchlist seen-marking must remain revision-scoped.\n";
        let result = lint_commit_message(message);
        assert_eq!(result.get("ok"), Some(&Value::Bool(true)));
        let subject = result.get("subject").unwrap();
        assert_eq!(subject.get("type").and_then(Value::as_str), Some("fix"));
        assert_eq!(
            subject.get("scope").and_then(Value::as_str),
            Some("watchlist")
        );
        assert_eq!(
            subject.get("summary").and_then(Value::as_str),
            Some("mark only viewed revision as seen")
        );
        let recognized = result.get("recognized_sections").unwrap();
        assert!(recognized
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some("Decision")));
        let candidates = result.get("memory_candidates").unwrap().as_array().unwrap();
        assert!(candidates
            .iter()
            .any(|c| c.get("type").and_then(Value::as_str) == Some("decision")));
    }

    #[test]
    fn parse_sections_accepts_standalone_headers() {
        assert_eq!(
            parse_sections(&["Problem:", "Standalone content."]),
            vec![("Problem".to_string(), "Standalone content.".to_string())]
        );
    }

    #[test]
    fn parse_sections_accepts_inline_and_multiline_content() {
        assert_eq!(
            parse_sections(&[
                "Problem: Initial content.",
                "Continuation.",
                "Decision: Chosen approach.",
            ]),
            vec![
                (
                    "Problem".to_string(),
                    "Initial content.\nContinuation.".to_string(),
                ),
                ("Decision".to_string(), "Chosen approach.".to_string()),
            ]
        );
    }

    #[test]
    fn parse_sections_append_duplicate_headers_deterministically() {
        assert_eq!(
            parse_sections(&["Problem: First.", "Problem:", "Second.", "Problem: Third.",]),
            vec![("Problem".to_string(), "First.\nSecond.\nThird.".to_string(),)]
        );
    }

    #[test]
    fn parse_sections_accepts_empty_inline_headers() {
        assert_eq!(
            parse_sections(&["Problem:   "]),
            vec![("Problem".to_string(), String::new())]
        );
    }

    #[test]
    fn parse_sections_accepts_unicode_inline_content_and_whitespace() {
        assert_eq!(
            parse_sections(&["Problem:\u{2003}Déjà vu — 問題"]),
            vec![("Problem".to_string(), "Déjà vu — 問題".to_string())]
        );
    }

    #[test]
    fn parse_sections_leave_unknown_headers_as_content() {
        assert_eq!(
            parse_sections(&[
                "Unknown: ignored before a known section",
                "Problem: Known.",
                "Unknown: retained inside the section",
            ]),
            vec![(
                "Problem".to_string(),
                "Known.\nUnknown: retained inside the section".to_string(),
            )]
        );
    }

    #[test]
    fn parse_sections_do_not_recognize_headers_mid_line_or_without_spacing() {
        assert_eq!(
            parse_sections(&[
                "The Problem: is described here.",
                "Problem:text without separator whitespace",
                "Decision: Valid header.",
                "The Problem: remains ordinary prose.",
            ]),
            vec![(
                "Decision".to_string(),
                "Valid header.\nThe Problem: remains ordinary prose.".to_string(),
            )]
        );
    }

    #[test]
    fn lint_rejects_missing_required_section() {
        let message = "feat(repo-memory): add commit hygiene tool\n\nProblem:\nAgents need a consistent commit format.\n\nDecision:\nAdd a linter and template generator.\n\nValidation:\n- Added tests.\n";
        let result = lint_commit_message(message);
        assert_eq!(result.get("ok"), Some(&Value::Bool(false)));
        let errors = result.get("errors").unwrap().as_array().unwrap();
        assert!(errors
            .iter()
            .any(|e| e.as_str() == Some("Missing required section: Rationale.")));
    }

    #[test]
    fn lint_empty_message_matches_python_key_order() {
        let result = lint_commit_message("\n\n");
        let json = pyjson::dumps_indent2(&result);
        // The empty-result branch orders required_sections BEFORE
        // recognized_sections (opposite of the normal branch).
        let required = json.find("\"required_sections\"").unwrap();
        let recognized = json.find("\"recognized_sections\"").unwrap();
        assert!(required < recognized);
        assert!(json.contains("\"Commit message is empty.\""));
    }

    #[test]
    fn lint_normal_result_key_order_and_warnings() {
        let long_summary = "x".repeat(80);
        let message = format!("docs: {long_summary}");
        let result = lint_commit_message(&message);
        let json = pyjson::dumps_indent2(&result);
        let recognized = json.find("\"recognized_sections\"").unwrap();
        let required = json.find("\"required_sections\"").unwrap();
        assert!(recognized < required);
        let warnings = result.get("warnings").unwrap().as_array().unwrap();
        assert_eq!(
            warnings[0].as_str(),
            Some("Subject is 86 characters; prefer 72 or fewer.")
        );
        assert_eq!(
            warnings[1].as_str(),
            Some("Subject has no scope; prefer `type(scope): summary` for durable routing.")
        );
        assert_eq!(result.get("ok"), Some(&Value::Bool(true)));
        assert!(result.get("errors").unwrap().as_array().unwrap().is_empty());
        assert!(result
            .get("required_sections")
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn subject_only_messages_pass_for_every_non_substantive_type() {
        for policy in COMMIT_POLICIES
            .iter()
            .filter(|policy| !policy.body_required)
        {
            let result = lint_commit_message(&format!("{}(scope): summary", policy.commit_type));
            assert_eq!(
                result.get("ok"),
                Some(&Value::Bool(true)),
                "{} should allow a subject-only message",
                policy.commit_type
            );
            assert!(result
                .get("required_sections")
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty());
        }
    }

    #[test]
    fn subject_only_messages_fail_for_every_substantive_type() {
        for policy in COMMIT_POLICIES.iter().filter(|policy| policy.body_required) {
            let result = lint_commit_message(&format!("{}(scope): summary", policy.commit_type));
            assert_eq!(result.get("ok"), Some(&Value::Bool(false)));
            assert_eq!(
                result
                    .get("required_sections")
                    .unwrap()
                    .as_array()
                    .unwrap()
                    .len(),
                4
            );
        }
    }

    #[test]
    fn subject_edge_cases_match_regex_semantics() {
        // Unsupported type is a distinct error.
        let result = lint_commit_message("wip: things");
        let errors = result.get("errors").unwrap().as_array().unwrap();
        assert!(errors.iter().any(|e| {
            e.as_str()
                == Some(
                    "Unsupported commit type `wip`. Allowed types: fix, feat, refactor, perf, test, docs, build, chore, revert.",
                )
        }));
        // Empty parens do not parse.
        let result = lint_commit_message("fix(): x");
        let errors = result.get("errors").unwrap().as_array().unwrap();
        assert!(errors.iter().any(|e| {
            e.as_str() == Some("Subject must match `type(scope): summary` or `type: summary`.")
        }));
        // Scope may contain an open paren (regex `[^)]+` allows it).
        let result = lint_commit_message(
            "fix(a(b): c\n\nProblem:\np\n\nDecision:\nd\n\nRationale:\nr\n\nValidation:\n- v\n",
        );
        assert_eq!(
            result
                .get("subject")
                .unwrap()
                .get("scope")
                .and_then(Value::as_str),
            Some("a(b")
        );
        // Whitespace-only summary: the subject line is stripped first, so
        // "fix:   " becomes "fix:" and fails the shape match (same as
        // Python — the summary-empty branch is unreachable post-strip).
        let result = lint_commit_message("fix:   ");
        let errors = result.get("errors").unwrap().as_array().unwrap();
        assert!(errors.iter().any(|e| {
            e.as_str() == Some("Subject must match `type(scope): summary` or `type: summary`.")
        }));
    }

    #[test]
    fn substantive_commit_with_no_body_gets_structured_body_error() {
        let result = lint_commit_message("feat(x): add thing");
        let errors = result.get("errors").unwrap().as_array().unwrap();
        assert_eq!(
            errors[0].as_str(),
            Some(
                "Structured body is required for substantive commits: Problem, Decision, Rationale, Validation."
            )
        );
        // Followed by the four missing-section errors, in order.
        assert_eq!(errors.len(), 5);
        assert_eq!(
            errors[1].as_str(),
            Some("Missing required section: Problem.")
        );
        assert_eq!(
            errors[4].as_str(),
            Some("Missing required section: Validation.")
        );
    }
}
