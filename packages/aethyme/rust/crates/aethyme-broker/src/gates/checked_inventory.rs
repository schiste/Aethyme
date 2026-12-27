//! The checked inventory of running gates.

use super::*;

/// Checked running gates per session, from one read of the run directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CheckedSessionGates {
    /// Sessions with at least one pidfile read; `None` is unknown.
    pub(super) sessions: std::collections::BTreeMap<i64, Option<Vec<String>>>,
}

impl CheckedSessionGates {
    /// The gates running for `session_id`: empty when it has no pidfile,
    /// `None` when its records could not be verified.
    pub(crate) fn session(&self, session_id: i64) -> Option<Vec<String>> {
        if session_id <= 0 {
            return None;
        }
        match self.sessions.get(&session_id) {
            None => Some(Vec::new()),
            Some(gates) => gates.clone(),
        }
    }
}

pub(super) fn checked_session_gate_inventory_until(
    main_root: &Path,
    mut expired: impl FnMut() -> bool,
    entry_budget: usize,
    wanted: impl Fn(i64) -> bool,
) -> Option<CheckedSessionGates> {
    if expired() {
        return None;
    }
    let mut directories = Vec::new();
    for path in [
        main_root.to_path_buf(),
        main_root.join(".aethyme"),
        main_root.join(".aethyme/run"),
        running_dir(main_root),
    ] {
        if expired() {
            return None;
        }
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                directories.push((path, metadata));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && path != main_root => {
                // A missing child beneath an exchanged parent is unknown.
                // Recheck every observed ancestor and the absent leaf rather
                // than treating a transient lookup failure as an empty set.
                for (parent, before) in &directories {
                    if expired() {
                        return None;
                    }
                    let after = std::fs::symlink_metadata(parent).ok()?;
                    if !same_gate_directory_version(before, &after) {
                        return None;
                    }
                }
                if !matches!(std::fs::symlink_metadata(&path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
                {
                    return None;
                }
                return (!expired()).then(CheckedSessionGates::default);
            }
            _ => return None,
        }
    }
    let run_dir = running_dir(main_root);
    let entries = std::fs::read_dir(&run_dir).ok()?;
    let mut inventory = CheckedSessionGates::default();
    for (seen, entry) in entries.enumerate() {
        if expired() || seen >= entry_budget {
            return None;
        }
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_str()?;
        let Some((session, gate)) = name
            .strip_suffix(".pid")
            .and_then(|stem| stem.split_once('-'))
        else {
            continue;
        };
        // Only a positive decimal session id is a session pidfile, exactly
        // as the `<session>-` prefix match of a single-session read.
        let Some(session) = (!session.starts_with('0')
            && session.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| session.parse::<i64>().ok())
        .flatten()
        .filter(|session| *session > 0) else {
            continue;
        };
        if !wanted(session) {
            continue;
        }
        let slot = inventory
            .sessions
            .entry(session)
            .or_insert_with(|| Some(Vec::new()));
        if gate.is_empty() {
            *slot = None;
            continue;
        }
        let record = match read_gate_pidfile_with_parser_until(
            &entry.path(),
            &mut expired,
            parse_checked_gate_pid_record,
        ) {
            Ok(Some(record)) => record,
            Ok(None) | Err(()) => {
                if expired() {
                    return None;
                }
                *slot = None;
                continue;
            }
        };
        match checked_gate_record_active(&record) {
            Some(true) => {
                if let Some(running) = slot.as_mut() {
                    running.push(gate.to_string());
                }
            }
            Some(false) => {}
            None => *slot = None,
        }
    }
    // Recheck the complete path version, including ancestors, so a transient
    // redirection or newly inserted registry entry invalidates the inventory.
    for (path, before) in &directories {
        if expired() {
            return None;
        }
        let after = std::fs::symlink_metadata(path).ok()?;
        if !same_gate_directory_version(before, &after) {
            return None;
        }
    }
    for running in inventory.sessions.values_mut().flatten() {
        running.sort();
    }
    (!expired()).then_some(inventory)
}
