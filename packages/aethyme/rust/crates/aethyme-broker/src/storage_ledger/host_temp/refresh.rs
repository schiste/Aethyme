//! Refreshing the reading when it is due.

use super::*;

/// Take a reading of `roots` within `budget` and persist it, unless the last
/// one is younger than [`REFRESH_EVERY`] and `force` is off. `beat` is the
/// worker's heartbeat: when it reports the lock lost, the reading stops and
/// nothing is written. Worker only.
pub fn refresh(
    host_state: &Path,
    roots: &[TempRoot],
    budget: Duration,
    force: bool,
    beat: &mut dyn FnMut() -> bool,
) -> io::Result<Reading> {
    // SAFETY: `geteuid` has no preconditions.
    let uid = unsafe { libc::geteuid() };
    refresh_as(host_state, roots, budget, force, beat, uid)
}

pub(super) fn refresh_as(
    host_state: &Path,
    roots: &[TempRoot],
    budget: Duration,
    force: bool,
    beat: &mut dyn FnMut() -> bool,
    uid: u32,
) -> io::Result<Reading> {
    let _span = crate::phase_telemetry::span("storage_host_temp_measure");
    let previous = Reading::load(host_state);
    let now = now_ms();
    // A reading stamped in the future (a clock that went back) is stale.
    if !force
        && previous.updated_at_ms > 0
        && previous.updated_at_ms <= now
        && now - previous.updated_at_ms < duration_ms(REFRESH_EVERY)
    {
        return Ok(previous);
    }
    let directory = host_state.join(HOST_TEMP_DIRECTORY);
    fs::create_dir_all(&directory)?;
    let salt = salt(&directory)?;
    let mut sizes: Sizes = fs::read(directory.join(SIZES_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut beat = Beat {
        beat,
        last: None,
        lost: false,
    };
    let started = Instant::now();
    let mut readings = Vec::new();
    for (index, root) in roots.iter().enumerate() {
        // Each remaining root gets an equal share of what is left.
        let left = budget.saturating_sub(started.elapsed());
        let share = left / u32::try_from(roots.len() - index).unwrap_or(1);
        let key = root.path.to_string_lossy().into_owned();
        let entry_sizes = sizes.entry(key).or_default();
        let reading = measure_root(
            root,
            Instant::now() + share,
            entry_sizes,
            &mut beat,
            &salt,
            uid,
        );
        if beat.lost {
            crate::phase_telemetry::add("storage_host_temp_lock_lost", Duration::ZERO);
            return Ok(previous);
        }
        readings.extend(reading);
    }
    let measured: BTreeSet<String> = readings
        .iter()
        .map(|reading| reading.path.to_string_lossy().into_owned())
        .collect();
    sizes.retain(|path, _| measured.contains(path));
    let mut history = previous.history;
    for reading in &readings {
        let last = history
            .iter()
            .rev()
            .find(|sample| sample.kind == reading.kind)
            .map_or(0, |sample| sample.at_ms);
        if now.saturating_sub(last) >= duration_ms(SAMPLE_EVERY) {
            history.push(Sample {
                at_ms: now,
                kind: reading.kind,
                bytes: reading.bytes,
                entries: reading.entries,
            });
        }
    }
    for kind in [TempKind::UserTemp, TempKind::SystemTmp] {
        let count = history.iter().filter(|sample| sample.kind == kind).count();
        let mut excess = count.saturating_sub(SAMPLES_PER_ROOT);
        history.retain(|sample| {
            if sample.kind == kind && excess > 0 {
                excess -= 1;
                false
            } else {
                true
            }
        });
    }
    let reading = Reading {
        updated_at_ms: now,
        roots: readings,
        history,
    };
    write_atomically(
        &directory.join(SIZES_FILE),
        &serde_json::to_vec(&sizes).map_err(io::Error::other)?,
    )?;
    write_atomically(
        &directory.join(READING_FILE),
        &serde_json::to_vec(&reading).map_err(io::Error::other)?,
    )?;
    Ok(reading)
}
