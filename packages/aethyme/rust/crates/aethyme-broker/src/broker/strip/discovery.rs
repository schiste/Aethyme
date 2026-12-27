//! Finding the regenerable directories of a checkout.

use super::*;

/// Count what one discovery found, by lane: `checkout_strip_discover_<lane>_`
/// `found` (at least one candidate), `nothing` (discovery completed with no
/// candidate; the strip then has nothing to do) or `failed` (it could not
/// complete: no `.git` entry, unreadable checkout, out of time). A discovery
/// that stopped at a bound is counted by `checkout_strip_discover_bounded`
/// (once per bound hit) as well as by its own outcome.
pub(crate) fn note_discovery_outcome(
    lane: DiscoveryLane,
    result: &Result<Vec<StripCandidate>, String>,
) {
    use DiscoveryLane::{Closed, Idle, IdleKeptSample};
    let name = match (lane, result) {
        (Closed, Ok(found)) if !found.is_empty() => "checkout_strip_discover_closed_found",
        (Closed, Ok(_)) => "checkout_strip_discover_closed_nothing",
        (Closed, Err(_)) => "checkout_strip_discover_closed_failed",
        (Idle, Ok(found)) if !found.is_empty() => "checkout_strip_discover_idle_found",
        (Idle, Ok(_)) => "checkout_strip_discover_idle_nothing",
        (Idle, Err(_)) => "checkout_strip_discover_idle_failed",
        (IdleKeptSample, Ok(found)) if !found.is_empty() => {
            "checkout_strip_discover_idle_kept_sample_found"
        }
        (IdleKeptSample, Ok(_)) => "checkout_strip_discover_idle_kept_sample_nothing",
        (IdleKeptSample, Err(_)) => "checkout_strip_discover_idle_kept_sample_failed",
    };
    crate::phase_telemetry::add(name, Duration::ZERO);
}

/// The catalogued regenerable directories of `worktree`, found where they
/// live without asking Git to walk anything: the checkout's top level and
/// its sub-directories are listed, and the level below those
/// ([`DISCOVERY_DEPTH`]) is probed with one `lstat` per catalogued name. A
/// catalogued directory, `.git`, `.aethyme` and broker runtime paths are
/// never entered, symlinks never followed, and every listing is bounded, so
/// discovery costs a few hundred directory reads at most however large the
/// tree. Whether a candidate is ignored, untracked and its tool's output is
/// judged by [`prove_strippable_all`], which records why one is kept.
///
/// The checkout must carry its own `.git` entry, so every Git call the
/// proof makes from it resolves to this checkout and no enclosing one.
pub(crate) fn regenerable_candidates(
    worktree: &Path,
    deadline: Instant,
) -> Result<Vec<StripCandidate>, String> {
    let _span = crate::phase_telemetry::span("checkout_strip_discover");
    match std::fs::symlink_metadata(worktree.join(".git")) {
        Ok(metadata) if metadata.is_file() || metadata.is_dir() => {}
        Ok(_) => return Err("the checkout's .git entry is neither a file nor a directory".into()),
        Err(error) => return Err(format!("the checkout has no .git entry: {error}")),
    }
    let mut candidates = Vec::new();
    let mut seen_directories = 0_usize;
    let mut deepest_probed = 0_usize;
    // (absolute directory, its path relative to the checkout)
    let mut level: Vec<(PathBuf, String)> = vec![(worktree.to_path_buf(), String::new())];
    'discovery: for depth in 0..=DISCOVERY_DEPTH {
        let mut next = Vec::new();
        for (directory, relative) in level {
            if Instant::now() >= deadline {
                return Err("discovery ran out of time".into());
            }
            if seen_directories >= DISCOVERY_DIRECTORIES_MAX
                || candidates.len() >= DISCOVERY_CANDIDATES_MAX
            {
                crate::phase_telemetry::add("checkout_strip_discover_bounded", Duration::ZERO);
                break 'discovery;
            }
            seen_directories += 1;
            let join = |name: &str| {
                if relative.is_empty() {
                    name.to_string()
                } else {
                    format!("{relative}/{name}")
                }
            };
            if depth == DISCOVERY_DEPTH {
                // The deepest level: probe the catalogued names only, in a
                // bounded number of directories.
                if deepest_probed >= DISCOVERY_DEEPEST_DIRECTORIES_MAX {
                    crate::phase_telemetry::add("checkout_strip_discover_bounded", Duration::ZERO);
                    continue;
                }
                deepest_probed += 1;
                // Only `node_modules` (workspace members): one `lstat` per
                // directory, each ~120 ms on a drive under deletion.
                let child = join("node_modules");
                if !crate::runtime_paths::is_broker_runtime_path(&child)
                    && std::fs::symlink_metadata(directory.join("node_modules"))
                        .is_ok_and(|metadata| metadata.is_dir())
                {
                    candidates.push(StripCandidate {
                        relative: child,
                        kind: StripKind::NodeModules,
                    });
                }
                continue;
            }
            let entries = match std::fs::read_dir(&directory) {
                Ok(entries) => entries,
                // The checkout itself must be readable; a sub-directory that
                // is not is only one place less to look.
                Err(error) if depth == 0 => {
                    return Err(format!("cannot list the checkout: {error}"));
                }
                Err(_) => continue,
            };
            for (count, entry) in entries.enumerate() {
                if count >= DISCOVERY_ENTRIES_MAX {
                    crate::phase_telemetry::add("checkout_strip_discover_bounded", Duration::ZERO);
                    break;
                }
                let Ok(entry) = entry else { continue };
                // `file_type` does not follow a symlink: a link is skipped.
                if !entry.file_type().is_ok_and(|file_type| file_type.is_dir()) {
                    continue;
                }
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if name == ".git" || name == ".aethyme" {
                    continue;
                }
                let child = join(&name);
                if crate::runtime_paths::is_broker_runtime_path(&child) {
                    continue;
                }
                if let Some(kind) = StripKind::for_name(&name) {
                    candidates.push(StripCandidate {
                        relative: child,
                        kind,
                    });
                    continue;
                }
                next.push((entry.path(), child));
            }
        }
        level = next;
    }
    candidates.sort_by(|left, right| left.relative.cmp(&right.relative));
    candidates.truncate(DISCOVERY_CANDIDATES_MAX);
    Ok(candidates)
}
