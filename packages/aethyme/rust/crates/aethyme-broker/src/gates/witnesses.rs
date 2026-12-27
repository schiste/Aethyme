//! Witnesses of running gates.

use super::*;

/// The structured form of [`running_gate_evidence_until`]: the same scan, the
/// same witnesses, each with the session and checkout it names, so a caller
/// asking about one checkout can set aside gates positively identified as
/// running somewhere else. Every witness the plain scan reports is here.
pub(crate) fn running_gate_witnesses_until(
    main_root: &Path,
    mut expired: impl FnMut() -> bool,
    entry_budget: Option<usize>,
) -> Option<Vec<RunningGateWitness>> {
    let run_dir = running_dir(main_root);
    let mut witnesses = Vec::new();
    let mut entries_seen = 0_usize;
    if expired() {
        return None;
    }
    let run_entries = std::fs::read_dir(&run_dir);
    if expired() {
        return None;
    }
    match run_entries {
        Ok(entries) => {
            for entry in entries {
                if expired() || entry_budget.is_some_and(|budget| entries_seen >= budget) {
                    return None;
                }
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(_) if entry_budget.is_some() => return None,
                    Err(error) => {
                        witnesses.push(RunningGateWitness::unknown(format!(
                            "gate run directory entry cannot be read: {error}"
                        )));
                        continue;
                    }
                };
                entries_seen = entries_seen.saturating_add(1);
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.ends_with(".pid") {
                    continue;
                }
                let record = match read_gate_pidfile_until(&path, &mut expired) {
                    Ok(record) => record,
                    Err(()) if entry_budget.is_some() => return None,
                    Err(()) => {
                        witnesses.push(RunningGateWitness::unknown(format!(
                            "gate pidfile {name} is unreadable"
                        )));
                        continue;
                    }
                };
                let Some(record) = record else {
                    witnesses.push(RunningGateWitness::unknown(format!(
                        "gate pidfile {name} is unreadable"
                    )));
                    continue;
                };
                let pid = record.pid.unwrap_or(record.pgid);
                if record.names_running_process() {
                    witnesses.push(RunningGateWitness {
                        evidence: format!("gate pidfile {name} names running process {pid}"),
                        session_id: gate_pidfile_session(&name),
                        checkout: record
                            .checkout
                            .map_or(GateWitnessCheckout::Unknown, GateWitnessCheckout::Recorded),
                    });
                }
                if expired() {
                    return None;
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match confirmed_absent_until(&run_dir, &mut expired) {
                Some(true) => {}
                Some(false) if entry_budget.is_some() => return None,
                Some(false) => {
                    witnesses.push(RunningGateWitness::unknown(format!(
                        "gate run directory cannot be read: {error}"
                    )));
                }
                None => return None,
            }
        }
        Err(_) if entry_budget.is_some() => return None,
        Err(error) => witnesses.push(RunningGateWitness::unknown(format!(
            "gate run directory cannot be read: {error}"
        ))),
    }
    let owners_dir = run_dir.join("owners");
    if expired() {
        return None;
    }
    let owner_entries = std::fs::read_dir(&owners_dir);
    if expired() {
        return None;
    }
    match owner_entries {
        Ok(entries) => {
            for entry in entries {
                if expired() || entry_budget.is_some_and(|budget| entries_seen >= budget) {
                    return None;
                }
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(_) if entry_budget.is_some() => return None,
                    Err(error) => {
                        witnesses.push(RunningGateWitness::unknown(format!(
                            "gate owner directory entry cannot be read: {error}"
                        )));
                        continue;
                    }
                };
                entries_seen = entries_seen.saturating_add(1);
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.ends_with(".lock") {
                    continue;
                }
                if expired() {
                    return None;
                }
                let file = match open_gate_owner_lock_probe(&entry.path()) {
                    Ok(file) => file,
                    Err(error) => {
                        witnesses.push(RunningGateWitness::unknown(format!(
                            "gate owner lock {name} cannot be opened: {error}"
                        )));
                        continue;
                    }
                };
                match file.try_lock() {
                    // Released at once: a probe, not a claim.
                    Ok(()) => {
                        // Dropping the file also releases it; report a failed unlock
                        // rather than discard it.
                        crate::warn_unrecorded("release a gate owner lock probe", file.unlock());
                    }
                    Err(std::fs::TryLockError::WouldBlock) => {
                        let holder = read_gate_owner_holder(&file);
                        witnesses.push(RunningGateWitness {
                            evidence: format!("gate owner lock {name} is held by a running gate"),
                            session_id: holder.as_deref().and_then(gate_owner_holder_session),
                            checkout: holder
                                .as_deref()
                                .and_then(verified_gate_owner_holder_checkout)
                                .map_or(
                                    GateWitnessCheckout::Unknown,
                                    GateWitnessCheckout::Recorded,
                                ),
                        });
                    }
                    Err(std::fs::TryLockError::Error(error)) => {
                        witnesses.push(RunningGateWitness::unknown(format!(
                            "gate owner lock {name} cannot be probed: {error}"
                        )));
                    }
                }
                if expired() {
                    return None;
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match confirmed_absent_until(&owners_dir, &mut expired) {
                Some(true) => {}
                Some(false) if entry_budget.is_some() => return None,
                Some(false) => {
                    witnesses.push(RunningGateWitness::unknown(format!(
                        "gate owner directory cannot be read: {error}"
                    )));
                }
                None => return None,
            }
        }
        Err(_) if entry_budget.is_some() => return None,
        Err(error) => witnesses.push(RunningGateWitness::unknown(format!(
            "gate owner directory cannot be read: {error}"
        ))),
    }
    witnesses.sort_by(|left, right| left.evidence.cmp(&right.evidence));
    (!expired()).then_some(witnesses)
}

/// The session a `<session>-<gate>.pid` file name names.
pub(super) fn gate_pidfile_session(name: &str) -> Option<i64> {
    let (session, _) = name.split_once('-')?;
    session.parse::<i64>().ok().filter(|session| *session > 0)
}
