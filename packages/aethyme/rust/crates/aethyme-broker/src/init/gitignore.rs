//! Writing the managed `.gitignore` block.

use super::*;

pub(super) fn ensure_gitignore_block(main_root: &Path) -> Check {
    let path = main_root.join(".gitignore");
    let original = match read_gitignore(&path, "scaffold.gitignore") {
        Ok(contents) => contents,
        Err(check) => return check,
    };
    let creating = original.is_none();
    let existing = original.unwrap_or_default();
    let managed_block = crate::runtime_paths::managed_gitignore_block();
    // A hand-maintained file without a managed block may still qualify when
    // every runtime path is ignored. A present managed block is always upgraded.
    if gitignore_contract_satisfied(&existing, &managed_block) {
        return Check {
            id: "scaffold.gitignore",
            status: CheckStatus::Pass,
            detail: ".gitignore covers broker runtime state".into(),
        };
    }
    if has_unterminated_managed_gitignore_block(&existing) {
        // Appending a second block here would make the next run's range
        // span from this orphaned begin marker to the appended end marker,
        // and replacing that range would delete the maintainer's rules in
        // between. Refuse instead of guessing where the block was meant to end.
        return Check {
            id: "scaffold.gitignore",
            status: CheckStatus::Fail,
            detail: UNTERMINATED_MANAGED_BLOCK_DETAIL.into(),
        };
    }
    let (updated, detail) =
        if let Some(updated) = replace_managed_gitignore_block(&existing, &managed_block) {
            (updated, "updated the aethyme-broker block in .gitignore")
        } else {
            let mut updated = existing;
            if !updated.is_empty() && !updated.ends_with('\n') {
                updated.push('\n');
            }
            if !updated.is_empty() {
                updated.push('\n');
            }
            updated.push_str(&managed_block);
            (updated, "appended the aethyme-broker block to .gitignore")
        };
    let written = if creating {
        publish_new(&path, &updated)
    } else {
        std::fs::write(&path, updated)
    };
    match written {
        Ok(()) => Check {
            id: "scaffold.gitignore",
            status: CheckStatus::Created,
            detail: detail.into(),
        },
        Err(err) => Check {
            id: "scaffold.gitignore",
            status: CheckStatus::Fail,
            detail: format!("cannot update .gitignore: {err}"),
        },
    }
}
