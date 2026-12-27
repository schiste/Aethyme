//! Finding ignored directory roots within a budget.

use super::*;

pub(in super::super) fn discover_ignored_directory_roots_bounded(
    root: &Path,
    checkout: &GitRepo,
    extras: &[String],
    deadline: Instant,
    entry_budget: usize,
) -> Result<IgnoredDirectoryDiscovery, ()> {
    let _git_deadline = crate::git::limit_git_until(deadline);
    let entries = checkout
        .ignored_paths_readonly_until(deadline)
        .map_err(|_| ())?;
    let mut discovery = IgnoredDirectoryDiscovery {
        entries,
        generic_roots: BTreeSet::new(),
        opaque_roots: BTreeSet::new(),
        complete: true,
        entries_examined: 0,
    };
    if discovery.entries.len() > entry_budget {
        discovery.complete = false;
    }
    let admitted = discovery.entries.len().min(entry_budget);
    let mut candidates = Vec::new();
    for entry in discovery.entries.iter().take(admitted) {
        if Instant::now() >= deadline {
            discovery.complete = false;
            break;
        }
        discovery.entries_examined = discovery.entries_examined.saturating_add(1);
        match entry.kind {
            crate::git::GitIgnoredPathKind::DirectoryRoot
            | crate::git::GitIgnoredPathKind::Protected => {
                let path = root.join(&entry.relative);
                discovery.opaque_roots.insert(path.clone());
                if entry.kind == crate::git::GitIgnoredPathKind::DirectoryRoot {
                    let depth = Path::new(&entry.relative).components().count();
                    if depth > ARTIFACT_SCAN_DEPTH {
                        discovery.complete = false;
                    } else if artifact_witness_for_with_extras(&path, extras).is_none() {
                        candidates.push(path);
                    }
                }
            }
            crate::git::GitIgnoredPathKind::Other => {}
        }
    }
    if Instant::now() >= deadline {
        discovery.complete = false;
    }
    // Prefer an outer opaque ignored folder so descendants are never scanned
    // or queued as a second removal target.
    candidates.sort_by(|left, right| {
        left.components()
            .count()
            .cmp(&right.components().count())
            .then_with(|| left.cmp(right))
    });
    for candidate in candidates {
        if !discovery
            .generic_roots
            .iter()
            .any(|parent| candidate.starts_with(parent))
        {
            discovery.generic_roots.insert(candidate);
        }
    }
    Ok(discovery)
}

impl BoundedArtifactDiscovery {
    pub(in super::super) fn new() -> Self {
        Self {
            classified: Vec::new(),
            complete: true,
            entries_examined: 0,
            depth_limited: false,
        }
    }
}

pub(in super::super) fn collect_artifact_dirs_bounded(
    root: &Path,
    extras: &[String],
    deadline: Instant,
    entry_budget: usize,
) -> BoundedArtifactDiscovery {
    collect_artifact_dirs_bounded_with_opaque_ignored_roots(
        root,
        extras,
        &BTreeSet::new(),
        deadline,
        entry_budget,
    )
}
