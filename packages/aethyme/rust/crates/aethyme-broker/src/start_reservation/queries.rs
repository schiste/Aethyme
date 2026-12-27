//! Which slugs and paths are reserved.

use super::*;

/// Whether `slug` has a reservation file, live or not. Called under the wide
/// lock after [`reap_stale`], so a remaining file is live or unreapable; both
/// keep the slug taken (invariant 5).
pub(crate) fn slug_is_reserved(main_root: &Path, slug: &str) -> bool {
    existing_reservations_directory(main_root)
        .is_some_and(|directory| reservation_path(&directory, slug).exists())
}

/// Live reservations: each one's slug (its file stem, which is also the
/// destination folder's name) and record. A record can be missing for the
/// instant between a start creating its file and writing it; the slug still
/// names the folder. A reader lock taken on a dead reservation is released at
/// once; it never removes anything.
fn live_reservations(main_root: &Path) -> Vec<(String, Option<ReservationRecord>)> {
    let Some(directory) = existing_reservations_directory(main_root) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return Vec::new();
    };
    let mut live = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(slug) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(RESERVATION_SUFFIX))
            .map(str::to_owned)
        else {
            continue;
        };
        let Ok(file) = open_existing(&path) else {
            continue;
        };
        let record = read_record(&file);
        match file.try_lock() {
            Ok(()) => {
                // A dead reservation: release the probe at once.
                file.unlock().ok();
            }
            Err(_) => live.push((slug, record)),
        }
    }
    live
}

/// Whether a running `broker start` has reserved checkout `path` of the
/// repository whose primary checkout is `main_root`: its reservation file
/// exists and its lock is held (by any process, this one included). This is
/// the stable helper every lane that retires, trashes, cleans, strips or
/// removes a checkout consults under the lifecycle claim.
///
/// The file is `<primary checkout>/.aethyme/run/start-reservations/<slug>.lock`
/// and the slug is the destination folder's name. A live reservation whose
/// record is not written yet matches by that folder name.
pub(crate) fn path_is_reserved(main_root: &Path, path: &Path) -> bool {
    let wanted = comparable(path);
    let folder = path.file_name().and_then(|name| name.to_str());
    live_reservations(main_root)
        .iter()
        .any(|(slug, record)| match record {
            Some(record) => {
                record.worktree_path == path || comparable(&record.worktree_path) == wanted
            }
            None => folder == Some(slug.as_str()),
        })
}

/// Checkout paths of live reservations. Each one is a checkout that has no
/// session row yet (a start releases its reservation once its row is
/// committed), so the checkout limit and the free-space reserve count them.
pub(crate) fn live_reserved_paths(main_root: &Path) -> Vec<PathBuf> {
    live_reservations(main_root)
        .into_iter()
        .filter_map(|(_, record)| record.map(|record| record.worktree_path))
        .collect()
}
