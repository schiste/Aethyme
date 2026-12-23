use super::*;

pub(in crate::explore) fn document_paths(
    root: &Path,
    deadline: Instant,
    tracked: bool,
) -> (Vec<String>, bool) {
    let population = if tracked {
        Population::TrackedDocuments
    } else {
        Population::Documents
    };
    match git_listing(root, deadline, None, population) {
        GitListing::Listed(paths, reason) => (paths, reason.is_some()),
        _ => (Vec::new(), true),
    }
}
pub(in crate::explore) fn knowledge_paths(
    root: &Path,
    deadline: Instant,
    read: Option<&str>,
) -> (Vec<String>, bool) {
    // Ask Git for the literal candidate first. Never open caller-provided
    // paths. Misses can be aliases or IDs, so keep the full discovery path.
    if let Some(path) = read.and_then(|q| q.trim().split('#').next())
        && visible(path)
        && !path.contains('\0')
        && let GitListing::Listed(paths, None) =
            git_listing(root, deadline, Some(path), Population::All)
        && paths.iter().any(|entry| entry.eq_ignore_ascii_case(path))
    {
        return (paths, false);
    }
    let listing = list_files(root, deadline);
    (listing.paths, listing.incomplete_reason.is_some())
}

struct Listing {
    paths: Vec<String>,
    incomplete_reason: Option<&'static str>,
}

fn list_files(root: &Path, deadline: Instant) -> Listing {
    match git_listing(root, deadline, None, Population::All) {
        GitListing::Listed(paths, incomplete_reason) => Listing {
            paths,
            incomplete_reason,
        },
        GitListing::TimedOut => Listing {
            paths: Vec::new(),
            incomplete_reason: Some("time_budget_exhausted"),
        },
        GitListing::NotARepository => {
            let mut paths = Vec::new();
            let complete = walk(root, root, deadline, &mut paths);
            paths.sort();
            Listing {
                paths,
                incomplete_reason: (!complete).then_some("time_budget_exhausted"),
            }
        }
    }
}
