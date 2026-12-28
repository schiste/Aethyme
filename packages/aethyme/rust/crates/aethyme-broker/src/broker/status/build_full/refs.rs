//! The checkout, upstream, baseline and integration refs.

use super::*;

/// The refs the document speaks about, as far as the budget allowed.
pub(super) struct RefFacts {
    pub(super) main_head: String,
    pub(super) upstream_ref: Option<String>,
    pub(super) upstream_head: Option<String>,
    pub(super) main_ahead_upstream_commits: u64,
    pub(super) main_behind_upstream_commits: u64,
    pub(super) baseline_ref: String,
    pub(super) baseline_head: String,
    pub(super) integration_relation: StatusIntegrationRelation,
    pub(super) integration_ahead_main_commits: u64,
}

pub(super) fn read_ref_facts(
    broker: &Broker,
    integration_head: &str,
    refresh: bool,
    deadline: Option<std::time::Instant>,
    budget_cut: &mut Vec<&'static str>,
) -> RefFacts {
    let before_deadline = || deadline.is_none_or(|deadline| std::time::Instant::now() < deadline);
    let mut refs_incomplete = false;
    let main_head = if before_deadline() {
        match broker.repo.head_commit() {
            Ok(head) => head,
            Err(_) => {
                refs_incomplete = true;
                String::new()
            }
        }
    } else {
        refs_incomplete = true;
        String::new()
    };
    let (upstream_ref, upstream_head) = if refresh && before_deadline() {
        let upstream = broker.repo.tracking_upstream();
        if !before_deadline() {
            refs_incomplete = true;
        }
        upstream
            .map(|(name, commit)| (Some(name), Some(commit)))
            .unwrap_or((None, None))
    } else {
        if refresh {
            refs_incomplete = true;
        }
        (None, None)
    };
    let mut main_ahead_upstream_commits = 0;
    let mut main_behind_upstream_commits = 0;
    if let Some(upstream) = upstream_head.as_deref() {
        if before_deadline() {
            match (
                broker.repo.commit_count_between(upstream, &main_head),
                broker.repo.commit_count_between(&main_head, upstream),
            ) {
                (Ok(ahead), Ok(behind)) => {
                    main_ahead_upstream_commits = ahead;
                    main_behind_upstream_commits = behind;
                }
                _ => refs_incomplete = true,
            }
        } else {
            refs_incomplete = true;
        }
    }
    let (baseline_ref, baseline_head) = read_baseline(broker, deadline, &mut refs_incomplete);
    let (integration_relation, integration_ahead_main_commits) = assess_integration_relation(
        broker,
        (integration_head, &baseline_head),
        refresh,
        deadline,
        &mut refs_incomplete,
    );
    if refs_incomplete {
        budget_cut.push("git_refs");
    }
    RefFacts {
        main_head,
        upstream_ref,
        upstream_head,
        main_ahead_upstream_commits,
        main_behind_upstream_commits,
        baseline_ref,
        baseline_head,
        integration_relation,
        integration_ahead_main_commits,
    }
}

fn read_baseline(
    broker: &Broker,
    deadline: Option<std::time::Instant>,
    refs_incomplete: &mut bool,
) -> (String, String) {
    let before_deadline = || deadline.is_none_or(|deadline| std::time::Instant::now() < deadline);
    // Against the published branch, not the checkout: the number answers
    // "what would publishing add to the default branch", which is the only
    // reading anyone acts on.
    let (baseline_ref, baseline_head) = if before_deadline() {
        match broker.publication_baseline() {
            Ok(baseline) => baseline,
            Err(_) => {
                *refs_incomplete = true;
                ("not inspected".into(), String::new())
            }
        }
    } else {
        *refs_incomplete = true;
        ("not inspected".into(), String::new())
    };
    (baseline_ref, baseline_head)
}

fn assess_integration_relation(
    broker: &Broker,
    (integration_head, baseline_head): (&str, &str),
    refresh: bool,
    deadline: Option<std::time::Instant>,
    refs_incomplete: &mut bool,
) -> (StatusIntegrationRelation, u64) {
    let before_deadline = || deadline.is_none_or(|deadline| std::time::Instant::now() < deadline);
    let (mut integration_relation, mut integration_ahead_main_commits) = if !refresh {
        (StatusIntegrationRelation::NotChecked, 0)
    } else if !before_deadline() || baseline_head.is_empty() {
        *refs_incomplete = true;
        (StatusIntegrationRelation::NotChecked, 0)
    } else if integration_head == baseline_head {
        (StatusIntegrationRelation::CurrentWithMain, 0)
    } else {
        match broker
            .repo
            .is_ancestor_checked(baseline_head, integration_head)
        {
            Ok(true) if before_deadline() => {
                match broker
                    .repo
                    .commit_count_between(baseline_head, integration_head)
                {
                    Ok(ahead) if before_deadline() => {
                        (StatusIntegrationRelation::AheadOfMain, ahead)
                    }
                    _ => {
                        *refs_incomplete = true;
                        (StatusIntegrationRelation::NotChecked, 0)
                    }
                }
            }
            Ok(false) if before_deadline() => (StatusIntegrationRelation::DivergedFromMain, 0),
            _ => {
                *refs_incomplete = true;
                (StatusIntegrationRelation::NotChecked, 0)
            }
        }
    };
    if !before_deadline() && refresh {
        *refs_incomplete = true;
        integration_relation = StatusIntegrationRelation::NotChecked;
        integration_ahead_main_commits = 0;
    }
    (integration_relation, integration_ahead_main_commits)
}
