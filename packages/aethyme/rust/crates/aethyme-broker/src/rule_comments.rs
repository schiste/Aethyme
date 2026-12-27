//! A configurable comment a review rule posts on a pull request (#596).
//!
//! A rule names a template from `[review.comments.<name>]` and a key:
//!
//! ```toml
//! [[review.trigger.rule]]
//! name = "large-pr-heads-up"
//! min_tier = "large"
//! comment = { template = "large-pr", key = "size-heads-up" }
//!
//! [review.comments.large-pr]
//! body = "This pull request is **{{tier}}** ({{files_changed}} files)."
//! ```
//!
//! **Only broker-measured values are interpolated.** A template may name the
//! variables in [`RULE_COMMENT_VARIABLES`] and nothing else, and none of them
//! carries text the pull request controls as prose: no title, body, branch or
//! commit message. The one value that can echo repository content -- the
//! classification's `reasons`, which name paths -- is rendered as plain text,
//! with Markdown and mentions neutralised. The template itself is the
//! operator's, and a mention written there is deliberate: that is how a bot is
//! summoned.
//!
//! **One comment per key and pull request**, found by a hidden marker
//! ([`marker`]) on its first line and edited in place. An unchanged rendering
//! is a no-op, so a tick that sees nothing new costs no write and notifies
//! nobody.

use crate::{ChangeClassification, OwnedComment, ReviewTriggerPolicy};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod actions;
mod plan;
mod render;
mod template;
mod wants;

pub use plan::own_rule_comments;
pub use plan::plan_rule_comments;
#[cfg(test)]
use render::escape_value;
pub use render::render_rule_comment;
pub use template::marker;
pub use template::rule_comment_key;
pub use template::template_variables;
pub use template::valid_key;
pub use wants::rule_comment_wants;

/// Every variable a comment template may name.
pub const RULE_COMMENT_VARIABLES: &[&str] = &[
    "tier",
    "risk",
    "files_changed",
    "lines_added",
    "lines_deleted",
    "churn",
    "signals",
    "reasons",
    "rule",
    "pr_number",
    "head",
    "head_short",
    "base",
];

const MARKER_PREFIX: &str = "<!-- aethyme:comment:";

const MARKER_SUFFIX: &str = " -->";

/// What a rule does with its comment once it stops matching.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnUnmatch {
    /// Leave the comment as it was last rendered.
    #[default]
    Keep,
    /// Delete it.
    Delete,
}

/// A rule's `comment = { template, key, on_unmatch }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleComment {
    /// A `[review.comments.<name>]` entry.
    pub template: String,
    /// Identifies the comment on the pull request; one comment per key.
    pub key: String,
    #[serde(default)]
    pub on_unmatch: OnUnmatch,
}

/// One `[review.comments.<name>]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommentTemplate {
    pub body: String,
}

/// What a rendered comment may name about its pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleCommentContext {
    pub pull_request: i64,
    pub head: String,
    pub base: String,
}

/// A comment a matching rule wants on the pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedComment {
    pub key: String,
    pub rule: String,
    pub body: String,
}

/// A comment whose rule stopped matching and that should go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RetiredComment {
    pub key: String,
    pub rule: String,
}

/// A comment whose rule may match, on a fact nobody read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UndecidedComment {
    pub key: String,
    pub rule: String,
    /// What was not read.
    pub unread: String,
}

/// The comments the rules want, and the ones they want gone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RuleCommentWants {
    pub post: Vec<PlannedComment>,
    pub retire: Vec<RetiredComment>,
    /// A rule that matched but whose comment could not be rendered.
    pub unrendered: Vec<RetiredComment>,
    pub undecided: Vec<UndecidedComment>,
}

/// One write a rule comment needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum RuleCommentAction {
    Create {
        key: String,
        rule: String,
        body: String,
    },
    Update {
        key: String,
        rule: String,
        comment_id: i64,
        body: String,
    },
    Delete {
        key: String,
        rule: String,
        comment_id: i64,
    },
}

/// One rule comment's decision, as `review plan` and `review run` report it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleCommentDecision {
    pub key: String,
    pub rule: String,
    /// `create`, `update`, `none`, `delete` or `suppressed`.
    pub decision: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

/// The rule comment writes for one pull request, and the decision behind each.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RuleCommentPlan {
    pub actions: Vec<RuleCommentAction>,
    pub decisions: Vec<RuleCommentDecision>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change() -> ChangeClassification {
        let policy = crate::ChangeClassificationPolicy {
            sensitive_paths: vec!["src/auth/**".into()],
            ..Default::default()
        };
        crate::classify_change(
            &policy,
            &crate::ChangeInputs {
                files: vec![crate::ChangedFile {
                    path: "src/auth/@everyone_[x](y).rs".into(),
                    old_path: None,
                    added: Some(1000),
                    deleted: Some(20),
                }],
                files_complete: true,
                from_fork: Some(false),
                first_time_contributor: Some(false),
                ..Default::default()
            },
        )
    }

    fn context() -> RuleCommentContext {
        RuleCommentContext {
            pull_request: 7,
            head: "0123456789abcdef0123".into(),
            base: "main".into(),
        }
    }

    #[test]
    fn templates_may_name_only_measured_variables() {
        assert_eq!(
            template_variables("{{tier}} and {{ churn }}").unwrap(),
            BTreeSet::from(["churn".to_string(), "tier".to_string()])
        );
        let error = template_variables("{{title}}").unwrap_err();
        assert!(error.contains("unknown variable `{{title}}`"), "{error}");
        assert!(template_variables("{{tier").is_err());
    }

    #[test]
    fn rendering_fills_variables_and_neutralises_repository_text() {
        let body = render_rule_comment(
            "size-heads-up",
            "**{{tier}}**: {{files_changed}} files, {{churn}} lines @codex review\n{{reasons}}",
            &change(),
            "big",
            &context(),
        );
        assert!(body.starts_with("<!-- aethyme:comment:size-heads-up -->\n"));
        assert!(body.contains("**large**: 1 files, 1020 lines @codex review"));
        // `reasons` is rendered inert too.
        assert!(body.contains("pr\\_size"), "{body}");
    }

    #[test]
    fn head_renders_the_full_classified_head() {
        let head = "0123456789abcdef0123456789abcdef01234567";
        let context = RuleCommentContext {
            head: head.into(),
            ..context()
        };
        let body = render_rule_comment(
            "override",
            "/review-override {{head}} trivial ({{head_short}})",
            &change(),
            "trivial",
            &context,
        );
        assert!(
            body.contains(&format!("/review-override {head} trivial (0123456789ab)")),
            "{body}"
        );
        assert!(template_variables("{{head}}").is_ok());
    }

    #[test]
    fn values_cannot_mention_link_or_break_lines() {
        let escaped = escape_value("@everyone [click](https://evil)\n<!-- x -->");
        assert!(!escaped.contains("@everyone"), "{escaped}");
        assert!(!escaped.contains("[click](https://evil)"), "{escaped}");
        assert!(!escaped.contains('\n'), "{escaped}");
        assert!(!escaped.contains("<!--"), "{escaped}");
    }

    #[test]
    fn a_key_is_read_only_from_a_comment_that_starts_with_the_marker() {
        assert_eq!(
            rule_comment_key("<!-- aethyme:comment:size-heads-up -->\nbody"),
            Some("size-heads-up")
        );
        assert_eq!(
            rule_comment_key("> <!-- aethyme:comment:size-heads-up -->\nquoted"),
            None
        );
        assert_eq!(rule_comment_key("<!-- aethyme:comment:a --> x -->"), None);
        assert!(!valid_key("Upper"));
        assert!(!valid_key("a -->"));
    }

    #[test]
    fn only_the_brokers_own_marked_comments_are_adopted() {
        let ours = format!("{}\nmine", marker("k"));
        let theirs = format!("{}\nspoofed", marker("k"));
        let found = own_rule_comments(
            [
                (1, "intruder", theirs.as_str()),
                (2, "aethyme-bot", ours.as_str()),
            ],
            "aethyme-bot",
        );
        assert_eq!(found["k"].id, 2);
    }

    fn wants() -> RuleCommentWants {
        RuleCommentWants {
            post: vec![PlannedComment {
                key: "k".into(),
                rule: "r".into(),
                body: format!("{}\nhello", marker("k")),
            }],
            retire: Vec::new(),
            unrendered: Vec::new(),
            undecided: Vec::new(),
        }
    }

    #[test]
    fn create_update_and_unchanged_are_decided_against_the_existing_comment() {
        let none = BTreeMap::new();
        let plan = plan_rule_comments(&wants(), Some(&none), None);
        assert!(matches!(
            plan.actions[..],
            [RuleCommentAction::Create { .. }]
        ));

        let same = BTreeMap::from([(
            "k".to_string(),
            OwnedComment {
                id: 9,
                body: format!("{}\nhello\n", marker("k")),
            },
        )]);
        let plan = plan_rule_comments(&wants(), Some(&same), None);
        assert!(plan.actions.is_empty());
        assert_eq!(plan.decisions[0].decision, "none");

        let stale = BTreeMap::from([(
            "k".to_string(),
            OwnedComment {
                id: 9,
                body: format!("{}\nold", marker("k")),
            },
        )]);
        let plan = plan_rule_comments(&wants(), Some(&stale), None);
        assert!(matches!(
            plan.actions[..],
            [RuleCommentAction::Update { comment_id: 9, .. }]
        ));
    }

    #[test]
    fn unreadable_comments_or_a_suppression_write_nothing() {
        let plan = plan_rule_comments(&wants(), None, None);
        assert!(plan.actions.is_empty());
        assert_eq!(plan.decisions[0].decision, "suppressed");
        let none = BTreeMap::new();
        let plan = plan_rule_comments(&wants(), Some(&none), Some("fork"));
        assert!(plan.actions.is_empty());
        assert_eq!(plan.decisions[0].why.as_deref(), Some("fork"));
    }

    #[test]
    fn the_writes_use_the_guard_allowlisted_forms() {
        let update = RuleCommentAction::Update {
            key: "k".into(),
            rule: "r".into(),
            comment_id: 9,
            body: "b".into(),
        };
        assert_eq!(
            update.gh_args("acme/product", 7),
            [
                "api",
                "-X",
                "PATCH",
                "repos/acme/product/issues/comments/9",
                "-f",
                "body=b"
            ]
        );
        assert!(matches!(
            crate::gh_ref_guard::assess(&update.gh_args("acme/product", 7), "acme/product"),
            crate::gh_ref_guard::Verdict::SafeWrite
        ));
        let delete = RuleCommentAction::Delete {
            key: "k".into(),
            rule: "r".into(),
            comment_id: 9,
        };
        assert!(matches!(
            crate::gh_ref_guard::assess(&delete.gh_args("acme/product", 7), "acme/product"),
            crate::gh_ref_guard::Verdict::SafeWrite
        ));
        let create = RuleCommentAction::Create {
            key: "k".into(),
            rule: "r".into(),
            body: "b".into(),
        };
        assert!(matches!(
            crate::gh_ref_guard::assess(&create.gh_args("acme/product", 7), "acme/product"),
            crate::gh_ref_guard::Verdict::NoRefWrite
        ));
    }
}
