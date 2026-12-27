//! The inventory of debt under a cache root.

use super::*;

/// Enumerate rotation witnesses and fixed retired-store names without
/// following entries. The listing is only a hint: `recover` opens and checks
/// every sidecar and tree again while holding the matching repository lease.
/// An incomplete inventory blocks legacy retired-tree cleanup for this pass,
/// because an unseen witness could own one of those trees.
pub(crate) fn inventory(
    cache_root: &Path,
    max_entries: usize,
    deadline: Instant,
) -> io::Result<DebtInventory> {
    if Instant::now() >= deadline {
        let mut inventory = DebtInventory::empty();
        inventory.complete = false;
        inventory.block_legacy_retired = true;
        return Ok(inventory);
    }
    let root = match open_cache_root(cache_root) {
        Ok(root) => root,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if cache_root_absent_under_observed_parent(cache_root, deadline)? {
                return Ok(DebtInventory::empty());
            }
            return Err(invalid_record(
                "preparation cache root changed while absence was being verified",
            ));
        }
        Err(error) => return Err(error),
    };
    let (names, complete) = directory_names(&root, max_entries, deadline)?;
    let mut repositories = BTreeSet::new();
    let mut inventory = DebtInventory {
        repositories: Vec::new(),
        blocked_repositories: BTreeSet::new(),
        complete,
        block_legacy_retired: !complete,
    };

    for name in names {
        if Instant::now() >= deadline {
            inventory.complete = false;
            inventory.block_legacy_retired = true;
            break;
        }
        let bytes = name.as_os_str().as_bytes();
        if let Some(rest) = bytes.strip_prefix(FRESH_STAGE_PREFIX.as_bytes()) {
            let Some(repository_bytes) = rest.get(..64) else {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
                continue;
            };
            let Ok(repository) = std::str::from_utf8(repository_bytes) else {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
                continue;
            };
            if !is_hex(repository, 64, 64) {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
                continue;
            }
            let suffix = &rest[64..];
            if suffix != b""
                && suffix != b".intent"
                && suffix != b".intent.scratch"
                && suffix != b".proof"
                && suffix != b".proof.scratch"
            {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
            }
            let repository = repository.to_owned();
            repositories.insert(repository.clone());
            inventory.blocked_repositories.insert(repository);
            continue;
        }
        if let Some(rest) = bytes.strip_prefix(RECORD_PREFIX.as_bytes()) {
            let Some(repository_bytes) = rest.get(..64) else {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
                continue;
            };
            let Ok(repository) = std::str::from_utf8(repository_bytes) else {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
                continue;
            };
            if !is_hex(repository, 64, 64) {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
                continue;
            }
            let repository = repository.to_owned();
            repositories.insert(repository.clone());
            inventory.blocked_repositories.insert(repository);
            let suffix = &rest[64..];
            if suffix != b".json" && suffix != SCRATCH_SUFFIX.as_bytes() {
                inventory.complete = false;
                inventory.block_legacy_retired = true;
            }
            continue;
        }

        if let Some(repository_bytes) = bytes.strip_suffix(b".retired") {
            let Ok(repository) = std::str::from_utf8(repository_bytes) else {
                continue;
            };
            if is_hex(repository, 64, 64) {
                repositories.insert(repository.to_owned());
                // A fixed retired tree without a validated sidecar is an
                // unresolved ownership state, never a legacy cleanup target.
                inventory.blocked_repositories.insert(repository.to_owned());
            }
        }
    }

    inventory.repositories = repositories.into_iter().collect();
    Ok(inventory)
}
