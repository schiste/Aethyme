//! Shared target inventory and file policy for deployment writers.

use std::path::Path;

use crate::templates;

/// Static template targets, in the Python `TARGETS` tuple order.
/// (relative path, template content). `CLAUDE.md` renders through the
/// agents document instead of its raw template.
pub const TARGETS: &[(&str, &str)] = &[
    ("CLAUDE.md", templates::AGENTS_MD),
    (".claude/skills/aethyme/SKILL.md", templates::SKILL_MD),
    (".codex/skills/aethyme/SKILL.md", templates::SKILL_MD),
    (".claude/skills/aethyme/references/broker.md", ""),
    (".codex/skills/aethyme/references/broker.md", ""),
    (
        ".claude/skills/aethyme/aethyme-explore",
        templates::AETHYME_EXPLORE,
    ),
    (
        ".codex/skills/aethyme/aethyme-explore",
        templates::AETHYME_EXPLORE,
    ),
    (
        ".claude/skills/aethyme/references/explore.md",
        templates::REF_EXPLORE_MD,
    ),
    (
        ".codex/skills/aethyme/references/explore.md",
        templates::REF_EXPLORE_MD,
    ),
    (
        ".claude/skills/aethyme/references/graph-task.md",
        templates::REF_GRAPH_TASK_MD,
    ),
    (
        ".codex/skills/aethyme/references/graph-task.md",
        templates::REF_GRAPH_TASK_MD,
    ),
    (
        ".claude/skills/aethyme/references/dead-code.md",
        templates::REF_DEAD_CODE_MD,
    ),
    (
        ".codex/skills/aethyme/references/dead-code.md",
        templates::REF_DEAD_CODE_MD,
    ),
    (
        ".claude/skills/aethyme/references/knowledge.md",
        templates::REF_KNOWLEDGE_MD,
    ),
    (
        ".codex/skills/aethyme/references/knowledge.md",
        templates::REF_KNOWLEDGE_MD,
    ),
    (
        ".claude/skills/aethyme/references/policy.md",
        templates::REF_POLICY_MD,
    ),
    (
        ".codex/skills/aethyme/references/policy.md",
        templates::REF_POLICY_MD,
    ),
    (
        ".claude/skills/aethyme-review-rule-maker/SKILL.md",
        templates::REVIEW_RULES_SKILL_MD,
    ),
    (
        ".codex/skills/aethyme-review-rule-maker/SKILL.md",
        templates::REVIEW_RULES_SKILL_MD,
    ),
    (
        ".claude/skills/aethyme-review-rule-maker/references/review-rules.md",
        templates::REVIEW_RULES_REFERENCE_MD,
    ),
    (
        ".codex/skills/aethyme-review-rule-maker/references/review-rules.md",
        templates::REVIEW_RULES_REFERENCE_MD,
    ),
    (
        ".claude/hooks/aethyme-load-context.sh",
        templates::LOAD_CONTEXT_SH,
    ),
];

#[derive(Debug, Clone)]
pub struct DeployAction {
    pub relative_path: String,
    pub action: &'static str, // "created", "updated", "unchanged"
}

/// Refuse to write through a symbolic link.
///
/// A repository can commit `.claude/skills` (or any deploy target, or any
/// directory above one) as a symlink that points outside the checkout, for
/// example into `$HOME`. Following it would let `enhance deploy` overwrite
/// and chmod files the repository does not own. Every component between
/// `repo` and `path` (inclusive) must therefore be a real file or directory,
/// and the deepest existing ancestor must canonicalize under the canonical
/// repository root. `repo` itself may be reached through a link.
pub(crate) fn ensure_no_symlink_in_path(repo: &Path, path: &Path) -> Result<(), String> {
    let relative = path.strip_prefix(repo).map_err(|_| {
        format!(
            "refusing to write {}: path is outside repository {}",
            path.display(),
            repo.display()
        )
    })?;
    let canonical_repo = repo
        .canonicalize()
        .map_err(|e| format!("{}: {e}", repo.display()))?;
    let mut current = repo.to_path_buf();
    let mut deepest_existing = repo.to_path_buf();
    for component in relative.components() {
        match component {
            std::path::Component::Normal(part) => current.push(part),
            _ => {
                return Err(format!(
                    "refusing to write {}: path must be a plain repository-relative path",
                    path.display()
                ));
            }
        }
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(format!(
                    "refusing to write through symlink {}: deploy targets and their parent directories must not be symbolic links",
                    current.display()
                ));
            }
            Ok(_) => deepest_existing = current.clone(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(format!("{}: {e}", current.display())),
        }
    }
    let canonical = deepest_existing
        .canonicalize()
        .map_err(|e| format!("{}: {e}", deepest_existing.display()))?;
    if !canonical.starts_with(&canonical_repo) {
        return Err(format!(
            "refusing to write {}: {} resolves outside repository {}",
            path.display(),
            deepest_existing.display(),
            canonical_repo.display()
        ));
    }
    Ok(())
}
