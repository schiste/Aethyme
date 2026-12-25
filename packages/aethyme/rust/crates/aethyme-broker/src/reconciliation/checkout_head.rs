//! Naming the commit a refusal compared against.

use super::*;

impl CheckoutHead {
    pub(super) fn describe(repo: &crate::git::GitRepo, upstream: &str, head: &str) -> Self {
        let expected = upstream
            .rsplit_once('/')
            .map_or(upstream, |(_, branch)| branch)
            .to_string();
        let current = repo
            .current_branch()
            .ok()
            .filter(|branch| !branch.is_empty());
        match current.as_deref() {
            Some(branch) if branch == expected => Self {
                name: format!("local {expected}"),
                label: format!("local {expected} {head}"),
                switch_hint: None,
            },
            current => {
                let (name, on) = match current {
                    Some("HEAD") | None => (
                        "the primary checkout's detached HEAD".to_string(),
                        "a detached HEAD".to_string(),
                    ),
                    Some(branch) => (
                        format!("the primary checkout's branch {branch}"),
                        format!("branch {branch}"),
                    ),
                };
                Self {
                    label: format!("{name} (HEAD {head}; {on}, not {expected})"),
                    name,
                    switch_hint: Some(format!(
                        "the primary checkout is on {on}, not {expected}: run `git switch {expected}` there (or compare {expected} itself), then rerun the dry-run; no refs or broker rows were changed"
                    )),
                }
            }
        }
    }
}
