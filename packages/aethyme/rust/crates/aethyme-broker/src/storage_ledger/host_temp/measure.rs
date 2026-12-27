//! Measuring one temporary root.

use super::*;

/// Measure one root until `deadline`, resuming from and updating `sizes`.
/// Entries owned by another user than `uid` are counted, never walked;
/// the broker's own alias directory (`ae<uid>`) is left out. `None` when the
/// root does not exist or the worker lock was lost.
pub(super) fn measure_root(
    root: &TempRoot,
    deadline: Instant,
    sizes: &mut BTreeMap<String, EntrySize>,
    beat: &mut Beat<'_>,
    salt: &[u8],
    uid: u32,
) -> Option<RootReading> {
    use std::os::unix::fs::MetadataExt as _;
    let started = Instant::now();
    if !beat.tick() {
        return None;
    }
    let metadata = fs::symlink_metadata(&root.path).ok()?;
    if !metadata.is_dir() {
        return None;
    }
    let device = metadata.dev();
    let alias = std::ffi::OsString::from(format!("ae{uid}"));
    let mut entries: Vec<Listed> = Vec::new();
    let (mut capped, mut other_users, mut excluded, mut seen) = (false, 0u64, 0u64, 0usize);
    if let Ok(listing) = fs::read_dir(&root.path) {
        for entry in listing.flatten() {
            seen += 1;
            if seen.is_multiple_of(CHECK_EVERY) && !beat.tick() {
                return None;
            }
            if entries.len() >= ENTRY_LIMIT {
                capped = true;
                break;
            }
            let name = entry.file_name();
            if name == alias {
                excluded += 1;
                continue;
            }
            let Ok(entry_metadata) = entry.metadata() else {
                continue;
            };
            if entry_metadata.uid() != uid {
                other_users += 1;
                continue;
            }
            entries.push(Listed {
                key: name_key(salt, &name),
                path: entry.path(),
                bytes: super::super::allocated(&entry_metadata),
                is_dir: entry_metadata.is_dir(),
                same_device: entry_metadata.dev() == device,
            });
        }
    }
    let present: BTreeSet<&str> = entries.iter().map(|entry| entry.key.as_str()).collect();
    sizes.retain(|key, _| present.contains(key.as_str()));
    // Unmeasured first, then the oldest complete size, and entries the
    // deadline cut short last, so one huge entry cannot starve the rest.
    entries.sort_by_key(|entry| match sizes.get(&entry.key) {
        None => (0, 0),
        Some(size) if size.complete => (1, size.measured_at_ms),
        Some(size) => (2, size.measured_at_ms),
    });
    let now = now_ms();
    let mut walked = 0u64;
    for entry in &entries {
        if Instant::now() >= deadline {
            break;
        }
        // A mount point at the top level: its own size only.
        let walk = if entry.is_dir && entry.same_device {
            walk_entry(&entry.path, entry.bytes, device, deadline, beat)
        } else {
            EntryWalk {
                bytes: entry.bytes,
                complete: true,
            }
        };
        if beat.lost {
            return None;
        }
        walked += 1;
        let previous = sizes.get(&entry.key).copied();
        let keep_previous = !walk.complete && previous.is_some_and(|size| size.bytes >= walk.bytes);
        if !keep_previous {
            sizes.insert(
                entry.key.clone(),
                EntrySize {
                    bytes: walk.bytes,
                    measured_at_ms: now,
                    complete: walk.complete,
                },
            );
        } else if let Some(size) = sizes.get_mut(&entry.key) {
            // Tried now: it goes to the back of its group.
            size.measured_at_ms = now;
        }
    }
    let unmeasured = entries
        .iter()
        .filter(|entry| !sizes.contains_key(&entry.key))
        .count() as u64;
    let incomplete = sizes.values().any(|size| !size.complete);
    let volume = super::super::check::statvfs(&root.path);
    crate::phase_telemetry::add("storage_host_temp_root_measured", started.elapsed());
    if unmeasured > 0 || incomplete {
        crate::phase_telemetry::add("storage_host_temp_partial", Duration::ZERO);
    }
    Some(RootReading {
        kind: root.kind,
        path: root.path.clone(),
        entries: entries.len() as u64,
        entries_capped: capped,
        other_users_entries: other_users,
        aethyme_entries_excluded: excluded,
        bytes: sizes.values().map(|size| size.bytes).sum(),
        unmeasured_entries: unmeasured,
        partial: capped || unmeasured > 0 || incomplete,
        free_bytes: volume.map(|(free, _)| free),
        total_bytes: volume.map(|(_, total)| total).filter(|total| *total > 0),
        walked_entries: walked,
        measure_ms: duration_ms(started.elapsed()),
    })
}
