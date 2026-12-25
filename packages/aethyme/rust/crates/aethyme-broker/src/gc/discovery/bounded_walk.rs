//! The bounded walk over a checkout.

use super::*;

pub(in super::super) fn collect_artifact_dirs_bounded_with_opaque_ignored_roots(
    root: &Path,
    extras: &[String],
    opaque_ignored_roots: &BTreeSet<PathBuf>,
    deadline: Instant,
    entry_budget: usize,
) -> BoundedArtifactDiscovery {
    fn visit(
        current: &Path,
        depth: usize,
        extras: &[String],
        opaque_ignored_roots: &BTreeSet<PathBuf>,
        deadline: Instant,
        entry_budget: usize,
        discovery: &mut BoundedArtifactDiscovery,
    ) {
        if !discovery.complete {
            return;
        }
        if depth > ARTIFACT_SCAN_DEPTH {
            // A depth cap is a discovery limit just like the entry budget: a
            // hidden cache may exist below this point, so the caller must not
            // advance the completed generation. Unlike the budget it does not
            // stop the walk: abandoning every sibling here left the shallow
            // Cargo target of a checkout with deep tracked fixtures unfound.
            discovery.depth_limited = true;
            return;
        }
        if Instant::now() >= deadline || discovery.entries_examined >= entry_budget {
            discovery.complete = false;
            return;
        }
        let entries = match std::fs::read_dir(current) {
            Ok(entries) => entries,
            Err(_) => {
                discovery.complete = false;
                return;
            }
        };
        for entry in entries {
            if Instant::now() >= deadline || discovery.entries_examined >= entry_budget {
                discovery.complete = false;
                return;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    discovery.complete = false;
                    return;
                }
            };
            discovery.entries_examined = discovery.entries_examined.saturating_add(1);
            let path = entry.path();
            if !is_real_directory(&path) {
                continue;
            }
            if path.file_name().is_some_and(|name| name == ".git") {
                continue;
            }
            if opaque_ignored_roots.contains(&path) {
                // A complete Git listing already classified this ignored root:
                // seeded above when witnessed, otherwise the opt-in lane
                // handles it as one unit. Never descend into its contents.
                continue;
            }
            if artifact_witness_for_with_extras(&path, extras).is_some() {
                discovery.classified.push(path);
                continue;
            }
            visit(
                &path,
                depth + 1,
                extras,
                opaque_ignored_roots,
                deadline,
                entry_budget,
                discovery,
            );
            if !discovery.complete {
                return;
            }
        }
    }

    let mut discovery = BoundedArtifactDiscovery::new();
    // A complete Git listing already names witnessed ignored build roots, so
    // they need no walk to be found; the walk skips them below.
    discovery.classified.extend(
        opaque_ignored_roots
            .iter()
            .filter(|path| {
                is_real_directory(path) && artifact_witness_for_with_extras(path, extras).is_some()
            })
            .cloned(),
    );
    visit(
        root,
        0,
        extras,
        opaque_ignored_roots,
        deadline,
        entry_budget,
        &mut discovery,
    );
    if discovery.depth_limited {
        discovery.complete = false;
    }
    discovery
}
