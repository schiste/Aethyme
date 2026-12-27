//! A scan of artifact directories until a deadline.

use super::*;

/// The measuring CLI scan also reports ignored directories outside the
/// artifact catalog. Each unknown directory may require a Git subprocess, so
/// the discovery walk shares the plan deadline and an entry cap with sizing.
pub(in super::super) fn collect_artifact_scan_until(
    root: &Path,
    extras: &[String],
    checkout: &GitRepo,
    deadline: Instant,
    entry_budget: usize,
) -> (ArtifactScan, bool) {
    let _git_deadline = crate::git::limit_git_until(deadline);

    #[allow(clippy::too_many_arguments)]
    fn visit(
        root: &Path,
        current: &Path,
        depth: usize,
        extras: &[String],
        checkout: &GitRepo,
        deadline: Instant,
        entry_budget: usize,
        entries_examined: &mut usize,
        scan: &mut ArtifactScan,
    ) -> bool {
        if Instant::now() >= deadline || *entries_examined >= entry_budget {
            return false;
        }
        if depth > ARTIFACT_SCAN_DEPTH {
            return false;
        }
        let Ok(entries) = std::fs::read_dir(current) else {
            return false;
        };
        for entry in entries {
            if Instant::now() >= deadline || *entries_examined >= entry_budget {
                return false;
            }
            let Ok(entry) = entry else {
                return false;
            };
            *entries_examined = (*entries_examined).saturating_add(1);
            let path = entry.path();
            if !is_real_directory(&path) || path.file_name().is_some_and(|name| name == ".git") {
                continue;
            }
            if artifact_witness_for_with_extras(&path, extras).is_some() {
                scan.classified.push(path);
                continue;
            }
            let name = path.file_name().and_then(|name| name.to_str());
            let is_unknown_name = name.is_some_and(|name| !is_known_artifact_name(name, extras));
            if is_unknown_name && let Some(relative) = repo_relative(root, &path) {
                if Instant::now() >= deadline {
                    return false;
                }
                let ignored = match checkout.path_is_ignored_checked(&relative) {
                    Ok(ignored) => ignored,
                    // A command failure is not evidence that the directory
                    // is safe to descend into or report as unignored.
                    Err(_) => return false,
                };
                if ignored {
                    scan.declined.push(path);
                    continue;
                }
            }
            if !visit(
                root,
                &path,
                depth + 1,
                extras,
                checkout,
                deadline,
                entry_budget,
                entries_examined,
                scan,
            ) {
                return false;
            }
        }
        true
    }

    let mut scan = ArtifactScan::default();
    let mut entries_examined = 0;
    let complete = visit(
        root,
        root,
        0,
        extras,
        checkout,
        deadline,
        entry_budget,
        &mut entries_examined,
        &mut scan,
    );
    (scan, complete)
}
