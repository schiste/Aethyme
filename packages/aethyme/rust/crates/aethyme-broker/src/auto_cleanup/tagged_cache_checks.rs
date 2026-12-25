//! Whether a tagged cache directory holds nothing protected.

use super::*;

/// The first bytes of a `CACHEDIR.TAG` under the Cache Directory Tagging
/// specification (<https://bford.info/cachedir/>).
const CACHEDIR_TAG_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// Entries a tagged cache may hold before cleanup stops checking it for
/// protected names and keeps it.
const TAGGED_CACHE_ENTRY_LIMIT: usize = 20_000;

/// Whether `directory` holds a regular `CACHEDIR.TAG` that begins with the
/// standard signature: the tool that wrote the cache declared it regenerable.
pub(crate) fn has_cache_directory_tag(directory: &Path) -> bool {
    use std::io::Read;
    let tag = directory.join("CACHEDIR.TAG");
    let Ok(metadata) = std::fs::symlink_metadata(&tag) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    let mut prefix = [0_u8; CACHEDIR_TAG_SIGNATURE.len()];
    std::fs::File::open(&tag)
        .and_then(|mut file| file.read_exact(&mut prefix))
        .is_ok_and(|()| prefix.as_slice() == CACHEDIR_TAG_SIGNATURE)
}

/// Names that never become disposable because a cache tag or a test-tool
/// witness sits above them: the secrets, keys, credentials, databases and
/// broker state a configured `regenerable` glob may never match
/// ([`GLOB_PROBES`]), plus SSH private keys (`id_*` without `.pub`) and
/// package-manager and password-store credential files. Case-insensitive:
/// `.env*`, anything containing `.sqlite` (its `-wal`, `-shm` and
/// `-journal` siblings included), `*.db` and its `-wal`, `-shm` and
/// `-journal` siblings, `*.tfstate` and `*.tfstate.*`, key stores and
/// credential files.
pub(super) fn protected_cache_entry(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with(".env")
        || lower == ".aethyme"
        || (lower.starts_with("id_") && !lower.ends_with(".pub"))
        || lower.contains(".sqlite")
        || lower.contains(".tfstate.")
        || [
            ".netrc",
            ".npmrc",
            ".pypirc",
            "credentials.json",
            ".git-credentials",
            ".pgpass",
        ]
        .contains(&lower.as_str())
        || [
            ".key",
            ".pem",
            ".p12",
            ".pfx",
            ".db",
            ".db-wal",
            ".db-shm",
            ".db-journal",
            ".kdbx",
            ".tfstate",
            ".jks",
            ".keystore",
        ]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
}

/// A tagged cache directory whose bounded walk finds no protected name.
pub(super) fn tagged_cache_without_protected_entries(directory: &Path) -> bool {
    has_cache_directory_tag(directory) && subtree_free_of_protected_entries(directory)
}

/// A bounded walk of the whole subtree finds no protected name. Symlinks are
/// judged by name and never followed; an unreadable entry, a non-Unicode
/// name or a walk past [`TAGGED_CACHE_ENTRY_LIMIT`] keeps the directory.
pub(super) fn subtree_free_of_protected_entries(directory: &Path) -> bool {
    let mut pending = vec![directory.to_path_buf()];
    let mut examined = 0_usize;
    while let Some(current) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            return false;
        };
        for entry in entries {
            examined += 1;
            if examined > TAGGED_CACHE_ENTRY_LIMIT {
                return false;
            }
            let Ok(entry) = entry else {
                return false;
            };
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                return false;
            };
            if protected_cache_entry(&name) {
                return false;
            }
            let Ok(file_type) = entry.file_type() else {
                return false;
            };
            if file_type.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    true
}
