//! Naming the children of an entry.

use super::*;

/// The children of an evictable entry: `<group>/<name>` for two-level
/// classes, `<name>` otherwise. A recovery-archive directory's children are
/// only its archive-shaped entries ([`is_archive_shaped`]); the rest
/// ([`foreign_archive_entries`]) follow, marked with [`FOREIGN_CHILD`]: they
/// are measured, never recorded or evicted as archives.
pub(super) fn child_names(class: Class, path: &Path) -> Vec<String> {
    if class == Class::RecoveryArchives {
        let foreign = foreign_archive_entries(path);
        for _ in &foreign {
            crate::phase_telemetry::add("storage_ledger_foreign_archive_entry", Duration::ZERO);
        }
        let mut names = Vec::new();
        for group in read_names(path) {
            let group_path = path.join(&group);
            if fs::symlink_metadata(&group_path).is_ok_and(|metadata| metadata.is_dir()) {
                names.extend(
                    read_names(&group_path)
                        .into_iter()
                        .filter(|name| {
                            !is_archive_marker_name(name)
                                && is_archive_shaped(&group_path.join(name), name)
                        })
                        .map(|name| format!("{group}/{name}")),
                );
            }
        }
        names.extend(
            foreign
                .into_iter()
                .map(|name| format!("{FOREIGN_CHILD}{name}")),
        );
        return names;
    }
    let mut names = Vec::new();
    for group in read_names(path) {
        let group_path = path.join(&group);
        // Gate caches are `<repository>/<key>`; the symbol index keeps
        // `v<schema>/<hash>.bin`, and each of those files is a child, or the
        // one versioned directory would always look in use.
        let grouped = class == Class::GateCache
            || (class == Class::SymbolIndex && is_schema_directory(&group));
        if !grouped {
            names.push(group);
        } else if fs::symlink_metadata(&group_path).is_ok_and(|metadata| metadata.is_dir()) {
            names.extend(
                read_names(&group_path)
                    .into_iter()
                    .filter(|name| !is_archive_marker_name(name))
                    .map(|name| format!("{group}/{name}")),
            );
        }
    }
    names
}

/// Whether `name` is the symbol index's schema directory (`v1`, `v2`, ...).
fn is_schema_directory(name: &str) -> bool {
    name.strip_prefix('v')
        .is_some_and(|digits| !digits.is_empty() && all(digits, |c| c.is_ascii_digit()))
}
