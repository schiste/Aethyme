//! Proving a row may be rebound, and rebinding it.

use super::*;

/// Rebind decisions for the rows `rows` of the trash `trash_dir` after a
/// remount: each `(entry name, device it is on now)`. A remount gives every
/// directory on the volume a new device number and keeps inode numbers, so
/// a row whose entry is found again on the trash's current device, with its
/// recorded inode and under the name the broker made for its session, is
/// the same directory: only its recorded device is stale.
///
/// Each row stands on its own proof: the trash, opened by name under its
/// pool without following a link, is the broker's (a real directory owned
/// by this user, closed to group and others, holding the broker's marker);
/// the row records another device than the trash's current one (a row on
/// the current device is never a remount: another inode there is another
/// directory); its entry is a real directory on the trash's current device
/// with the recorded inode; and the entry name is a broker entry name whose
/// session field is the row's session. The name is generated once per move
/// (milliseconds, session, mover pid, nonce) and never reused, so no other
/// row's state is needed: a row refused for good never blocks the others,
/// and rows written before several remounts are each rebound.
///
/// Nothing is concluded, and nothing counted, when the directory is not
/// named as the trash, no pool or trash can be opened by that path (an
/// unmounted volume, a link), or no row records another device than the
/// trash's: the trash's ownership, mode and marker are checked only once
/// some row needs a rebind. Refusals are counted per row into `tally`
/// (rebinds are counted by the caller once written). Read-only; the trash
/// is never created.
pub(crate) fn rebind_rows(
    trash_dir: &Path,
    rows: &BTreeMap<String, TrashRow>,
    tally: &mut RebindTally,
) -> Vec<(String, u64)> {
    if trash_dir.file_name().and_then(|name| name.to_str()) != Some(TRASH_DIR) {
        return Vec::new();
    }
    let Some(pool) = trash_dir.parent() else {
        return Vec::new();
    };
    let Ok(pool_fd) = open_dir_nofollow(pool) else {
        return Vec::new();
    };
    let Ok(trash) = openat_dir_nofollow(pool_fd.as_raw_fd(), TRASH_DIR) else {
        return Vec::new();
    };
    let Ok(stat) = fstat(trash.as_raw_fd()) else {
        return Vec::new();
    };
    #[allow(clippy::unnecessary_cast)]
    let current_device = stat.st_dev as u64;
    let applying = rows
        .iter()
        .filter(|(_, row)| row.device != current_device)
        .collect::<Vec<_>>();
    if applying.is_empty() {
        return Vec::new();
    }
    let _span = crate::phase_telemetry::span("checkout_trash_rebind");
    // SAFETY: `geteuid` has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if !is_directory(&stat)
        || stat.st_uid != uid
        || stat.st_mode & 0o077 != 0
        || !holds_broker_marker(trash.as_raw_fd())
    {
        for _ in &applying {
            tally.refuse(RebindRefusal::TrashUnverified);
        }
        return Vec::new();
    }
    let mut decided = Vec::new();
    let mut old_devices = std::collections::BTreeSet::new();
    for (name, row) in applying {
        match rebind_proof(trash.as_raw_fd(), current_device, name, row) {
            Ok(device) => {
                old_devices.insert(row.device);
                decided.push((name.clone(), device));
            }
            Err(cause) => tally.refuse(cause),
        }
    }
    if old_devices.len() > 1 {
        tally.proven_old_devices_mixed += 1;
        crate::phase_telemetry::add(
            "checkout_trash_rebind_proven_old_devices_mixed",
            Duration::ZERO,
        );
    }
    decided
}

/// The per-row proof of [`rebind_rows`] in the verified trash `trash_fd`
/// on `current_device`: the device to rebind `row` (recorded as `name`) to.
fn rebind_proof(
    trash_fd: RawFd,
    current_device: u64,
    name: &str,
    row: &TrashRow,
) -> Result<u64, RebindRefusal> {
    if !is_broker_entry_name_for(name, row.session_id) {
        return Err(RebindRefusal::NameNotForSession);
    }
    let stat = fstatat_nofollow(trash_fd, name).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            RebindRefusal::EntryMissing
        } else {
            RebindRefusal::EntryUnreadable
        }
    })?;
    if !is_directory(&stat) {
        return Err(RebindRefusal::NotADirectory);
    }
    #[allow(clippy::unnecessary_cast)]
    let (device, inode) = (stat.st_dev as u64, stat.st_ino as u64);
    if device != current_device {
        return Err(RebindRefusal::EntryOnOtherDevice);
    }
    if inode != row.inode {
        return Err(RebindRefusal::InodeChanged);
    }
    Ok(device)
}

/// Whether the trash open as `trash_fd` holds the broker's marker: a
/// regular file (opened without following a link or blocking on a FIFO)
/// with the broker's content.
fn holds_broker_marker(trash_fd: RawFd) -> bool {
    let Ok(marker) = c_name(TRASH_MARKER) else {
        return false;
    };
    // SAFETY: `marker` is NUL-terminated and `trash_fd` is open.
    let Ok(fd) = checked(unsafe {
        libc::openat(
            trash_fd,
            marker.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    }) else {
        return false;
    };
    // SAFETY: `fd` was just opened and is owned here.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    let regular =
        fstat(file.as_raw_fd()).is_ok_and(|stat| stat.st_mode & libc::S_IFMT == libc::S_IFREG);
    let mut content = String::new();
    regular
        && std::io::Read::read_to_string(&mut file, &mut content).is_ok()
        && content == TRASH_MARKER_CONTENT
}

/// Rebind the stored row `name` of one trash's `entries` from `read` (the
/// row [`rebind_rows`] proved) to `device` (the device that proof was taken
/// against), inside the caller's compare-and-set: only when the stored row
/// is still exactly `read`. Only the device changes and the identity mark
/// is cleared; a pending row stays pending. True when rebound.
pub(crate) fn apply_rebind(
    entries: &mut BTreeMap<String, TrashRow>,
    name: &str,
    read: &TrashRow,
    device: u64,
) -> bool {
    match entries.get_mut(name) {
        Some(stored) if stored == read => {
            stored.device = device;
            stored.identity_mismatch = None;
            true
        }
        _ => false,
    }
}
