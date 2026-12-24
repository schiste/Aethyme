//! Human output of a plan.

use super::*;

pub(super) fn render_plan(plan: &FirstEnrollmentPlan) {
    println!(
        "First enrollment: {} @ {}",
        plan.remote_base.default_branch_ref,
        &plan.remote_base.exact_sha[..12]
    );
    println!("Plan digest: {}", plan.plan_digest);
    println!("Planned paths: {}", plan.planned_paths.len());
    println!(
        "Local default: {} ahead, {} behind upstream",
        plan.local_ahead_upstream_commits, plan.local_behind_upstream_commits
    );
    println!("Hook manager: {:?}", plan.hook_manager.kind);
    for warning in &plan.warnings {
        println!("Warning: {warning}");
    }
    for blocker in &plan.blockers {
        println!("Blocked: {blocker}");
    }
    println!("Safe: {}", plan.safe);
    println!("Next: {}", plan.next_action);
}

pub(super) fn render_change_inventory(plan: &FirstEnrollmentPlan, migration_diff: &str) -> String {
    let mut rendered = String::new();
    let remote = escape_terminal_field(&plan.remote_base.remote);
    let default_branch_ref = escape_terminal_field(&plan.remote_base.default_branch_ref);
    let _ = writeln!(
        rendered,
        "First-enrollment generated output preview for {}:",
        remote
    );
    let _ = writeln!(
        rendered,
        "Configured origin/default ref: {}/{} @ {}",
        remote, default_branch_ref, plan.remote_base.exact_sha
    );
    let _ = writeln!(
        rendered,
        "Generated outputs grouped by ownership; per-file generator-source mapping is unavailable."
    );
    let _ = writeln!(rendered, "Plan digest: {}", plan.plan_digest);
    let _ = writeln!(
        rendered,
        "Raw generated diff: {} bytes; SHA-256 (raw) {}",
        migration_diff.len(),
        plan.generated_tree.diff_sha256
    );
    for (ownership, title) in [
        (
            RepositoryPathOwnership::AethymeOwned,
            "  Aethyme-owned outputs:",
        ),
        (
            RepositoryPathOwnership::ManagedBlock,
            "  Managed-block outputs:",
        ),
        (
            RepositoryPathOwnership::RepositoryOwned,
            "  Repository-owned policy/config outputs:",
        ),
    ] {
        let _ = writeln!(rendered, "{title}");
        let mut found = false;
        for change in &plan.generated_changes {
            if change.ownership != ownership {
                continue;
            }
            found = true;
            let _ = writeln!(
                rendered,
                "    {:?} {} {} -> {}",
                change.action,
                escape_terminal_field(&change.path),
                change.before_sha256.as_deref().unwrap_or("missing"),
                change.after_sha256.as_deref().unwrap_or("missing")
            );
        }
        if !found {
            let _ = writeln!(rendered, "    (none)");
        }
    }
    rendered.push_str("Migration diff:\n");
    if migration_diff.is_empty() {
        rendered.push_str("(no changes)\n");
        return bound_change_inventory_output(rendered);
    }

    let (preview, truncated) =
        bounded_terminal_text_preview(migration_diff, DIFF_PREVIEW_LIMIT_BYTES);
    rendered.push_str(&preview);
    if !preview.ends_with('\n') {
        rendered.push('\n');
    }
    if truncated {
        let _ = writeln!(
            rendered,
            "[terminal-safe diff preview truncated at a complete line boundary: showing {} escaped bytes from {} raw diff bytes; raw SHA-256 covers the complete proposal]",
            preview.len(),
            migration_diff.len()
        );
    }
    bound_change_inventory_output(rendered)
}

pub(super) fn bound_change_inventory_output(rendered: String) -> String {
    let preview_limit = CHANGE_INVENTORY_OUTPUT_LIMIT_BYTES
        .saturating_sub(CHANGE_INVENTORY_TRUNCATION_NOTICE.len());
    let (mut preview, truncated) = bounded_terminal_text_preview(&rendered, preview_limit);
    if truncated {
        preview.push_str(CHANGE_INVENTORY_TRUNCATION_NOTICE);
    }
    preview
}
