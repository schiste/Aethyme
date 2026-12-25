//! The README that says how to restore an archive.

use super::*;

/// Restore steps written into the archive, specific to what it holds.
pub(super) fn restore_readme(plan: &CleanupResolvePlan, has_bundle: bool) -> String {
    let checkout = if has_bundle {
        format!(
            "   git fetch <this-archive>/{BUNDLE_FILE} HEAD\n   git switch --detach FETCH_HEAD   # {}\n",
            plan.head
        )
    } else {
        format!(
            "   git switch --detach {}   # already on a delivery target\n",
            plan.head
        )
    };
    let branch_roots_note = if is_retirement_archive_schema(plan.recovery_archive_schema_version) {
        let recorded_tip = plan.branch_tip.as_deref().unwrap_or("unknown");
        let checkout_branch = plan
            .checkout_branch_ref
            .as_deref()
            .unwrap_or("detached checkout");
        let checkout_tip = plan.checkout_branch_tip.as_deref().unwrap_or("unknown");
        format!(
            "`HEAD` is the captured checkout. The manifest records the session branch `{}` at `{recorded_tip}` and the branch actually checked out `{checkout_branch}` at `{checkout_tip}`. If those identities differ, retirement preserves the distinct branch refs; restore the intended root explicitly instead of substituting one for another.\n\n",
            plan.branch_ref
        )
    } else {
        String::new()
    };
    format!(
        "# Recovery archive for broker session {id}\n\n\
         {branch_roots_note}\
         Written by `aethyme broker finish cleanup resolve {id} --archive` before the worktree\n\
         `{path}` was removed. `{MANIFEST_FILE}` lists every part with its SHA-256.\n\
         Policy-approved ignored output was not archived; reinstall generated dependencies if needed.\n\
         Protected standalone ignored paths are listed in `manifest.json` and stored in `{IGNORED_DIRECTORY}/`.\n\n\
         To restore into a NEW checkout of the same repository (never over a checkout in use):\n\n\
         1. Check out the session head:\n{checkout}\
         2. Re-apply the staged changes, then the unstaged ones (skip an empty patch):\n\
            git apply --index <this-archive>/{STAGED_PATCH_FILE}\n\
            git apply <this-archive>/{UNSTAGED_PATCH_FILE}\n\
         3. Copy back the untracked files and their permission bits:\n\
            cp -pR <this-archive>/{UNTRACKED_DIRECTORY}/. .\n\
         4. Copy back protected ignored files and links, if present:\n\
            cp -pR <this-archive>/{IGNORED_DIRECTORY}/. .\n",
        id = plan.session_id,
        path = plan.worktree_path,
    )
}
