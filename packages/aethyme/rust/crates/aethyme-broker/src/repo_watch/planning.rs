//! Deciding the events of one poll.

use super::*;

/// What one poll decides about one repository, before anything is stored.
///
/// `previous` is the stored seen set: `(pr_number, is_open, is_draft)`.
/// `complete` says the listing was not truncated, so a seen PR that is absent
/// is known to be closed.
pub(crate) fn plan_repository_events(
    watch: &RepositoryWatch,
    previous: &[(i64, bool, bool)],
    open: &[RepositoryPullRequest],
) -> Vec<(RepositoryPullRequest, RepositoryEventKind)> {
    let wanted: BTreeSet<RepositoryEventKind> = watch.event_kinds.iter().copied().collect();
    let excluded: BTreeSet<String> = watch
        .exclude_authors
        .iter()
        .map(|author| author.to_ascii_lowercase())
        .collect();
    let mut events = Vec::new();
    for pr in open {
        if pr
            .author
            .as_deref()
            .is_some_and(|author| excluded.contains(&author.to_ascii_lowercase()))
        {
            continue;
        }
        let seen = previous.iter().find(|(number, _, _)| *number == pr.number);
        let kind = match seen {
            None => {
                if pr.is_draft && !watch.include_drafts {
                    None
                } else {
                    Some(RepositoryEventKind::Opened)
                }
            }
            Some((_, was_open, was_draft)) => {
                if !was_open {
                    if pr.is_draft && !watch.include_drafts {
                        None
                    } else {
                        Some(RepositoryEventKind::Reopened)
                    }
                } else if *was_draft && !pr.is_draft {
                    Some(RepositoryEventKind::ReadyForReview)
                } else {
                    None
                }
            }
        };
        if let Some(kind) = kind
            && wanted.contains(&kind)
        {
            events.push((pr.clone(), kind));
        }
    }
    events
}
