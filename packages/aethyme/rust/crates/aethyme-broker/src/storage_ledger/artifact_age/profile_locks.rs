//! Cargo profile locks and when a target was last used.

use super::*;

/// Take the build locks of `target`'s profiles, then list its profiles and
/// read its last use again under them: a build that ran between the first
/// listing and the locks is seen, and a profile that appeared meanwhile
/// (not locked) counts as a running build. `None` for the locks when a build
/// holds one.
pub(super) fn lock_then_read(target: &Path) -> (Option<ProfileLocks>, u64) {
    let first = profiles(target);
    #[cfg(test)]
    BEFORE_LOCK_FOR_TEST.with(|hook| {
        if let Some(hook) = hook.borrow().as_ref() {
            hook(target);
        }
    });
    let locks = lock_profiles(&first);
    let current = profiles(target);
    let last_use = last_use_ms(target, &current);
    let unlocked_new = current.iter().any(|profile| !first.contains(profile));
    if unlocked_new {
        return (None, last_use);
    }
    (locks, last_use)
}

/// Cargo's build locks on a target's profiles, held by this worker.
pub(super) struct ProfileLocks(#[allow(dead_code)] Vec<fs::File>);

/// Take every profile's `.cargo-lock` (Cargo's build lock) without
/// waiting; `None` when a build holds one or one cannot be opened. A profile
/// without the file has never been built by Cargo and needs none.
pub(super) fn lock_profiles(profiles: &[PathBuf]) -> Option<ProfileLocks> {
    let mut held = Vec::new();
    for profile in profiles {
        let file = match fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(profile.join(".cargo-lock"))
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        if file.try_lock().is_err() {
            return None;
        }
        held.push(file);
    }
    Some(ProfileLocks(held))
}

fn access_ms(metadata: &fs::Metadata) -> u64 {
    metadata
        .accessed()
        .ok()
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// When a target was last used (see the module): directory modification
/// times, and the access and modification times of the files Cargo reads
/// on every invocation but this worker never reads.
fn last_use_ms(target: &Path, profiles: &[PathBuf]) -> u64 {
    let mut newest = 0_u64;
    let mut newest_unit = 0_u64;
    let epoch_ms = |time: SystemTime| {
        time.duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
            })
    };
    let mut modified = |path: &Path| {
        if let Ok(metadata) = fs::symlink_metadata(path) {
            newest = newest.max(super::super::mtime_ms(&metadata));
        }
    };
    modified(target);
    for profile in profiles {
        modified(profile);
        for name in [".fingerprint", "deps", "build", "incremental"] {
            modified(&profile.join(name));
        }
        if let Ok(Some(written)) =
            crate::cargo_target_prune::last_unit_write(profile, &mut || false)
        {
            newest_unit = newest_unit.max(epoch_ms(written));
        }
    }
    newest = newest.max(newest_unit);
    let mut files = vec![target.join(".rustc_info.json")];
    files.extend(profiles.iter().map(|profile| profile.join(".cargo-lock")));
    for file in files {
        if let Ok(metadata) = fs::symlink_metadata(&file)
            && metadata.is_file()
        {
            newest = newest
                .max(super::super::mtime_ms(&metadata))
                .max(access_ms(&metadata));
        }
    }
    newest
}
