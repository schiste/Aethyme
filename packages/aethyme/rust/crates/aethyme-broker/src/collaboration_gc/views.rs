//! Surveying materialized views.

use super::*;

/// Bytes under `path`, never following a link.
fn tree_bytes(path: &Path) -> u64 {
    let mut total = 0;
    let mut pending = vec![path.to_path_buf()];
    while let Some(next) = pending.pop() {
        let Ok(metadata) = std::fs::symlink_metadata(&next) else {
            continue;
        };
        if metadata.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&next) {
                pending.extend(entries.filter_map(Result::ok).map(|entry| entry.path()));
            }
        } else {
            total += metadata.len();
        }
    }
    total
}

/// Whether someone holds the lock file at `path`. A missing file is not
/// held, and is never created here.
fn lock_held(path: &Path) -> Result<bool, GcError> {
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(io(path, source)),
    };
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(source)) => Err(io(path, source)),
    }
}

/// The `view` class (#684). A live view's `CURRENT` generation is retained.
/// Reclaimable: every generation of a retired view; a superseded generation
/// once `CURRENT` has named a newer one for longer than grace; a build
/// directory older than grace whose build lock nobody holds. Never: a
/// pinned generation, `CURRENT`, anything in a held view, or anything while
/// the view is being built. Links are unknown and never followed.
/// The time a view survey judges age against.
#[derive(Clone, Copy)]
pub(super) struct ViewClock {
    pub(super) now: i64,
    pub(super) grace_ms: i64,
}

pub(super) fn survey_views(
    store: &CollaborationStore,
    clock: ViewClock,
    own_view_locks: &BTreeSet<String>,
    retained: &mut BTreeMap<RetentionClass, ClassTotal>,
    protected_bytes: &mut u64,
    unknown: &mut Vec<String>,
    candidates: &mut BTreeMap<String, GcItem>,
) -> Result<(), GcError> {
    let ViewClock { now, grace_ms } = clock;
    let views_root = crate::analysis_view::views_root(store);
    debug_assert_eq!(views_root, store.project_dir().join("views"));
    for view in real_dir_entries(store, "views", unknown)? {
        let name = view
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string();
        let relview = format!("views/{name}");
        if !real_dir(store, &relview, unknown)? {
            if std::fs::symlink_metadata(&view).is_ok_and(|metadata| metadata.is_file()) {
                unknown.push(relview);
            }
            continue;
        }
        // A build lock the caller (apply) holds itself is not a build.
        let building = !own_view_locks.contains(&name) && lock_held(&view.join(".build.lock"))?;
        let retired = std::fs::symlink_metadata(view.join("RETIRED"))
            .is_ok_and(|metadata| metadata.is_file());
        let current = match crate::analysis_view::current_generation(&view) {
            Ok(current) => current,
            Err(_) => {
                // An unreadable pointer: nothing in this view is judged.
                unknown.push(format!("{relview}/CURRENT"));
                *protected_bytes += tree_bytes(&view);
                continue;
            }
        };
        let superseded_for_grace = std::fs::symlink_metadata(view.join("CURRENT"))
            .is_ok_and(|metadata| metadata.is_file())
            && modified_ms(&view.join("CURRENT")).is_some_and(|ms| ms <= now - grace_ms);
        let held = match crate::analysis_view::live_holds(&view, now) {
            Ok(holds) => {
                unknown.extend(
                    holds
                        .unknown
                        .into_iter()
                        .map(|file| format!("{relview}/holds/{file}")),
                );
                holds.count > 0
            }
            Err(_) => {
                unknown.push(format!("{relview}/holds"));
                true
            }
        };
        for entry in real_dir_entries(store, &relview, unknown)? {
            let file = entry
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string();
            let relpath = format!("{relview}/{file}");
            let metadata =
                std::fs::symlink_metadata(&entry).map_err(|source| io(&entry, source))?;
            let is_dir = metadata.is_dir();
            let generation = file
                .strip_prefix("gen-")
                .and_then(|n| n.parse::<u64>().ok())
                .filter(|_| is_dir);
            if let Some(generation) = generation {
                let bytes = tree_bytes(&entry);
                if Some(generation) == current && !retired {
                    let total = retained.entry(RetentionClass::View).or_default();
                    total.objects += 1;
                    total.bytes += bytes;
                    continue;
                }
                let pinned = lock_held(&entry.join(".pin"))?;
                let eligible = retired || superseded_for_grace;
                if building || held || pinned || !eligible {
                    *protected_bytes += bytes;
                    continue;
                }
                candidates.insert(
                    relpath.clone(),
                    GcItem {
                        kind: ItemKind::ViewGeneration,
                        relpath,
                        bytes,
                        class: RetentionClass::View,
                    },
                );
            } else if file.starts_with("building-") && is_dir {
                let bytes = tree_bytes(&entry);
                let young = modified_ms(&entry).is_none_or(|ms| ms > now - grace_ms);
                if building || young {
                    *protected_bytes += bytes;
                    continue;
                }
                candidates.insert(
                    relpath.clone(),
                    GcItem {
                        kind: ItemKind::ViewBuild,
                        relpath,
                        bytes,
                        class: RetentionClass::View,
                    },
                );
            } else if matches!(
                file.as_str(),
                ".build.lock" | ".lifecycle.lock" | "CURRENT" | "CURRENT.tmp" | "RETIRED"
            ) && metadata.is_file()
                || (file == "holds" && is_dir)
            {
                continue;
            } else {
                unknown.push(relpath);
            }
        }
    }
    Ok(())
}
