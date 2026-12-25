//! The cheap signal that a checkout changed.

use super::*;

/// What a checkout looked like from its files, cheaply: HEAD's commit, the
/// index, the checkout root and the exclude files that decide what is
/// untracked. Equal signals before and after a judgment mean none of these
/// moved while it ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckoutSignal {
    pub(super) head: String,
    pub(super) parts: Vec<String>,
}

pub(crate) fn checkout_signal(worktree: &Path) -> Option<CheckoutSignal> {
    let (admin, common) = checkout_admin_dirs(worktree)?;
    let head = registration_head(&common, &admin).1?;
    Some(CheckoutSignal {
        head,
        parts: vec![
            format!("index={}", file_state(&admin.join("index"))),
            format!("root={}", file_state(worktree)),
            format!(".gitignore={}", file_state(&worktree.join(".gitignore"))),
            format!("info/exclude={}", file_state(&common.join("info/exclude"))),
        ],
    })
}
