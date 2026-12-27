//! Canonical templates, embedded at build time from
//! `packages/aethyme/skills/aethyme/` (paths are relative to this source
//! file: crate `src/` → up four levels → the package root).
//!
//! Embedding is the sanctioned packaging change of the Phase 2 port: an
//! installed binary deploys without a source checkout. Template CONTENT
//! flipped to `aethyme ...` spellings on 2026-07-30 (Class 3 change,
//! in lockstep with verify-playground.sh greps and the consumer
//! registry); the wrapper scripts' `record-wrapper-invocation` calls
//! flipped to the native `aethyme` router (guarded by `command -v
//! aethyme`) in the Phase 3 hook flip, same lockstep protocol. Current
//! templates resolve the installed runtime through PATH.

pub const AGENTS_MD: &str = include_str!("../../../../skills/aethyme/AGENTS.md");
pub const SKILL_MD: &str = include_str!("../../../../skills/aethyme/SKILL.md");
pub const REF_EXPLORE_MD: &str = include_str!("../../../../skills/aethyme/references/explore.md");
pub const REF_GRAPH_TASK_MD: &str =
    include_str!("../../../../skills/aethyme/references/graph-task.md");
pub const REF_DEAD_CODE_MD: &str =
    include_str!("../../../../skills/aethyme/references/dead-code.md");
pub const REF_KNOWLEDGE_MD: &str =
    include_str!("../../../../skills/aethyme/references/knowledge.md");
/// Commit format, branch and review practice, and generated-file upkeep:
/// the detail the generated root guidance compresses to a few lines
/// (recovery plan P4.5).
pub const REF_POLICY_MD: &str = include_str!("../../../../skills/aethyme/references/policy.md");
pub const LOAD_CONTEXT_SH: &str =
    include_str!("../../../../skills/aethyme/aethyme-load-context.sh");
pub const AETHYME_EXPLORE: &str = include_str!("../../../../skills/aethyme/aethyme-explore");

/// The review-rule-maker skill: the procedure for writing a repository's
/// `[review.*]` policy, and the field grammar it needs. Shipped with the tool
/// rather than linked from it, because the skill is read by an agent working
/// in a repository that may have no network and is certainly not going to
/// fetch a guide mid-task.
pub const REVIEW_RULES_SKILL_MD: &str =
    include_str!("../../../../skills/aethyme-review-rule-maker/SKILL.md");
pub const REVIEW_RULES_REFERENCE_MD: &str =
    include_str!("../../../../skills/aethyme-review-rule-maker/references/review-rules.md");

/// The full `skills/aethyme/` template directory as (relative path within
/// the skill dir, content, executable) — the source tree
/// `deploy_skills` copies. Order matches a sorted directory walk.
pub const AETHYME_SKILL_FILES: &[(&str, &str, bool)] = &[
    ("AGENTS.md", AGENTS_MD, false),
    ("SKILL.md", SKILL_MD, false),
    ("aethyme-explore", AETHYME_EXPLORE, true),
    ("aethyme-load-context.sh", LOAD_CONTEXT_SH, true),
    ("references/dead-code.md", REF_DEAD_CODE_MD, false),
    ("references/explore.md", REF_EXPLORE_MD, false),
    ("references/graph-task.md", REF_GRAPH_TASK_MD, false),
    ("references/knowledge.md", REF_KNOWLEDGE_MD, false),
    ("references/policy.md", REF_POLICY_MD, false),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_templates_are_runtime_self_contained() {
        assert!(AGENTS_MD.contains("aethyme explore"));
        assert!(!AGENTS_MD.contains("{{AETHYME_ROOT}}"));
        assert!(!SKILL_MD.contains("{{AETHYME_ROOT}}"));
        assert!(!LOAD_CONTEXT_SH.contains("{{AETHYME_ROOT}}"));
        assert!(!AETHYME_EXPLORE.contains("{{AETHYME_ROOT}}"));
        assert!(SKILL_MD.starts_with("---"));
        assert!(LOAD_CONTEXT_SH.starts_with("#!"));
        assert!(!REF_EXPLORE_MD.is_empty());
        assert!(!REF_GRAPH_TASK_MD.is_empty());
        assert!(!REF_DEAD_CODE_MD.is_empty());
        assert!(REF_KNOWLEDGE_MD.contains("aethyme knowledge coverage"));
        assert!(REF_POLICY_MD.contains("## Commit Hygiene"));
        assert!(REF_POLICY_MD.contains("## Branch And Review Practices"));
        assert!(!AETHYME_EXPLORE.is_empty());
        assert!(REVIEW_RULES_SKILL_MD.starts_with("---"));
        assert!(REVIEW_RULES_SKILL_MD.contains("name: aethyme-review-rule-maker"));
        // The skill's whole value is that it drives the dry run rather than
        // describing it, so losing that command would leave prose.
        assert!(REVIEW_RULES_SKILL_MD.contains("aethyme broker advanced review plan"));
        assert!(REVIEW_RULES_REFERENCE_MD.contains("[[review.trigger.rule]]"));
    }

    #[test]
    fn graph_task_template_sections_are_unique() {
        for heading in [
            "## Task Scope And Anchors",
            "## Context Packs",
            "## Verification Discipline",
        ] {
            assert_eq!(
                REF_GRAPH_TASK_MD.matches(heading).count(),
                1,
                "expected exactly one `{heading}` section",
            );
        }
    }
}
