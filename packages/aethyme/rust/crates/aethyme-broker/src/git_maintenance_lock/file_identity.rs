//! What identifies one file.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn file_identity(metadata: &fs::Metadata) -> FileIdentity {
    use std::os::unix::fs::MetadataExt;
    FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        mode: metadata.mode(),
        uid: metadata.uid(),
        links: metadata.nlink(),
        size: metadata.size(),
        modified: Timestamp {
            seconds: metadata.mtime(),
            nanoseconds: metadata.mtime_nsec().max(0) as u32,
        },
        changed: Timestamp {
            seconds: metadata.ctime(),
            nanoseconds: metadata.ctime_nsec().max(0) as u32,
        },
        birth: metadata.created().ok().and_then(system_time_timestamp),
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn stat_matches_identity(stat: &libc::stat, identity: &FileIdentity) -> bool {
    let base = i128::from(stat.st_dev) == i128::from(identity.device)
        && i128::from(stat.st_ino) == i128::from(identity.inode)
        && i128::from(stat.st_mode) == i128::from(identity.mode)
        && i128::from(stat.st_uid) == i128::from(identity.uid)
        && i128::from(stat.st_nlink) == i128::from(identity.links)
        && i128::from(stat.st_size) == i128::from(identity.size);
    #[cfg(target_os = "linux")]
    let timestamps_match = {
        i128::from(stat.st_mtime) == i128::from(identity.modified.seconds)
            && i128::from(stat.st_mtime_nsec) == i128::from(identity.modified.nanoseconds)
            && i128::from(stat.st_ctime) == i128::from(identity.changed.seconds)
            && i128::from(stat.st_ctime_nsec) == i128::from(identity.changed.nanoseconds)
    };
    #[cfg(target_os = "macos")]
    let timestamps_match = {
        let birth_matches = identity.birth.as_ref().is_some_and(|birth| {
            i128::from(stat.st_birthtime) == i128::from(birth.seconds)
                && i128::from(stat.st_birthtime_nsec) == i128::from(birth.nanoseconds)
        });
        i128::from(stat.st_mtime) == i128::from(identity.modified.seconds)
            && i128::from(stat.st_mtime_nsec) == i128::from(identity.modified.nanoseconds)
            && i128::from(stat.st_ctime) == i128::from(identity.changed.seconds)
            && i128::from(stat.st_ctime_nsec) == i128::from(identity.changed.nanoseconds)
            && birth_matches
    };
    base && timestamps_match
}

fn system_time_timestamp(value: std::time::SystemTime) -> Option<Timestamp> {
    let duration = value.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(Timestamp {
        seconds: i64::try_from(duration.as_secs()).ok()?,
        nanoseconds: duration.subsec_nanos(),
    })
}

pub(super) fn effective_uid() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: geteuid reads the process effective UID and dereferences no pointers.
        unsafe { libc::geteuid() }
    }
    #[cfg(not(unix))]
    {
        0
    }
}
