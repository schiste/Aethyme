//! Where the checkout stands relative to integration.

use super::*;

pub(super) fn read_main_ancestry(
    broker: &Broker,
    (main_head, integration_head): (&str, &str),
    refresh: bool,
    deadline: Option<std::time::Instant>,
    budget_cut: &mut Vec<&'static str>,
) -> (bool, u64) {
    let before_deadline = || deadline.is_none_or(|deadline| std::time::Instant::now() < deadline);
    let main_is_ancestor = if refresh && before_deadline() && !main_head.is_empty() {
        let ancestry = if main_head == integration_head {
            Some(true)
        } else {
            broker
                .repo
                .is_ancestor_checked(main_head, integration_head)
                .ok()
        };
        if !before_deadline() || ancestry.is_none() {
            if !budget_cut.contains(&"git_refs") {
                budget_cut.push("git_refs");
            }
            false
        } else {
            ancestry.unwrap_or(false)
        }
    } else {
        false
    };
    let ahead_main_commits = if refresh && before_deadline() && !main_head.is_empty() {
        match broker
            .repo
            .commit_count_between(main_head, integration_head)
        {
            Ok(count) if before_deadline() => count,
            _ => {
                if !budget_cut.contains(&"git_refs") {
                    budget_cut.push("git_refs");
                }
                0
            }
        }
    } else {
        if refresh && !budget_cut.contains(&"git_refs") {
            budget_cut.push("git_refs");
        }
        0
    };
    (main_is_ancestor, ahead_main_commits)
}
