//! Preparing the package store.

use super::*;

/// Where a preparation whose repository store is unusable keeps its own
/// manager stores, inside its digest directory.
const ISOLATED_PACKAGE_STORES_DIR: &str = "isolated-package-stores";

/// Set up the package store for one preparation and describe it. A store
/// that cannot be created falls back to the digest directory (the earlier
/// layout) with a warning; a compatibility link that cannot be created is
/// only warned about. Neither fails the preparation.
pub(super) fn prepare_package_store(
    worktree: &Path,
    cache_dir: &Path,
    scope: package_store::PackageStoreScope,
    repository: &str,
    runtimes: Vec<package_store::RuntimeIdentity>,
) -> package_store::PackageStoreReport {
    let names = PreparationPackageCache::ALL.map(PreparationPackageCache::directory_name);
    let volume_free_bytes_before = package_store::volume_free_bytes(worktree);
    let (path, scope, compatibility_links) = match scope {
        package_store::PackageStoreScope::Repository => {
            match package_store::ensure_shared_store(cache_dir, &names) {
                Ok(store_root) => {
                    let linked = package_store::link_digest_directory(cache_dir, &names)
                        .unwrap_or_else(|error| {
                            eprintln!(
                                "warning: aethyme could not link {} to the repository package store; commands using $AETHYME_PREPARE_CACHE_DIR/<store> keep a digest-specific store: {error}",
                                cache_dir.display()
                            );
                            Vec::new()
                        });
                    (store_root, scope, linked)
                }
                Err(error) => {
                    // The digest directory may already hold links to the
                    // unusable store; isolate this run's stores beside them.
                    let isolated = cache_dir.join(ISOLATED_PACKAGE_STORES_DIR);
                    eprintln!(
                        "warning: aethyme could not create the repository package store; this preparation uses isolated stores under {}: {error}",
                        isolated.display()
                    );
                    let path = match package_store::ensure_real_directory(&isolated) {
                        Ok(()) => isolated,
                        Err(_) => cache_dir.to_path_buf(),
                    };
                    (path, package_store::PackageStoreScope::PerInput, Vec::new())
                }
            }
        }
        package_store::PackageStoreScope::PerInput => (cache_dir.to_path_buf(), scope, Vec::new()),
    };
    let same_volume = package_store::same_volume(&path, worktree);
    let import_method = package_store::probe_import_method(&path, same_volume);
    package_store::PackageStoreReport {
        path,
        scope,
        key: package_store::PackageStoreKey {
            repository: repository.to_owned(),
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
        },
        runtimes,
        same_volume,
        import_method,
        compatibility_links,
        volume_free_bytes_before,
        volume_free_bytes_after: None,
        volume_bytes_allocated: None,
        cache_root_placement: None,
        output_share: None,
    }
}
