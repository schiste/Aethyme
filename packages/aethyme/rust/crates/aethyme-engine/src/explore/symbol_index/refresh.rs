//! Refreshing the last-use time of a cache file.

use super::*;

pub(in crate::explore) fn refresh_use(location: &Path) {
    refresh_use_after(location, USE_REFRESH_AFTER);
}

fn refresh_use_after(location: &Path, after: std::time::Duration) {
    let Ok(file) = std::fs::File::open(location) else {
        return;
    };
    let stale = file
        .metadata()
        .and_then(|metadata| metadata.modified())
        .is_ok_and(|modified| modified.elapsed().is_ok_and(|age| age >= after));
    if stale {
        let _ = file.set_modified(std::time::SystemTime::now());
    }
}
