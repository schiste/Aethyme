use super::*;

pub(super) fn process(
    kind: FileKind,
    target: &Target,
    wiring: &Wiring,
    apply: bool,
    backup_dir: &Path,
    locations: &Locations,
) -> FileResult {
    let real = match repair::real_path(&target.path, locations.home.as_deref()) {
        Ok(real) => real,
        Err(state) => return empty(kind, target, state, None),
    };
    if apply {
        repair::sweep_temporaries(&real);
    }
    let mut result = empty(kind, target, "scanned", None);
    let mut backup: Option<PathBuf> = None;
    for attempt in 1..=repair::ATTEMPTS {
        if attempt > 1 {
            repair::backoff(attempt);
        }
        let (bytes, before, mode) = match repair::fingerprint(&real) {
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                result.state = "absent";
                return result;
            }
            Err(_) => {
                result.state = "unreadable";
                return result;
            }
        };
        let Ok(text) = String::from_utf8(bytes.clone()) else {
            result.state = "parse_error";
            result.detail = Some("not UTF-8".into());
            return result;
        };
        let (new_text, changes) = match render(kind, &text, wiring) {
            Ok(rendered) => rendered,
            Err(detail) => {
                result.state = "parse_error";
                result.detail = Some(detail);
                return result;
            }
        };
        result.diff = masked_diff(kind, &text, &new_text, &target.path.display().to_string());
        result.changes = changes;
        // A literal token in a file others can read is a leaked token: refuse
        // (check and apply alike), whether this run writes it or the entry
        // already holds it.
        if let Some(token) = &wiring.literal_token
            && kind != FileKind::ClaudeSettings
            && new_text.contains(token.as_str())
            && mode & 0o077 != 0
        {
            result.state = "refused_loose_permissions";
            result.detail = Some(format!(
                "the file is mode {mode:04o} and would hold the front-door token: run \
                 `chmod 600` on it (or use the env-var form without --literal-token); \
                 nothing was written"
            ));
            return result;
        }
        let writes = new_text != text;
        if !apply || !writes {
            return result;
        }
        // The result must still parse, and every entry we meant to wire must
        // now be there.
        if render(kind, &new_text, wiring).is_err() {
            result.state = "write_failed";
            result.detail = Some("the rewritten file did not verify; nothing written".into());
            return result;
        }
        if backup.is_none() {
            match repair::write_backup(backup_dir, target, &bytes) {
                Ok(path) => backup = Some(path),
                Err(error) => {
                    result.state = "write_failed";
                    result.detail = Some(format!("cannot write the backup: {error}"));
                    return result;
                }
            }
        }
        result.backup.clone_from(&backup);
        match repair::swap(&real, new_text.as_bytes(), mode, &before, &mut || {}) {
            Ok(true) => {
                result.state = "repaired";
                for change in &mut result.changes {
                    if change.state == "would_change" {
                        change.state = "changed";
                    }
                }
                return result;
            }
            Ok(false) => {}
            Err(error) => {
                result.state = "write_failed";
                result.detail = Some(error.to_string());
                return result;
            }
        }
    }
    result.state = "contended";
    result
}

/// Record a run in `events.jsonl` (counts only).
pub fn record(host: &Path, report: &Report, command_ms: u64) {
    let failed = report.files.iter().any(|file| {
        matches!(
            file.state,
            "contended" | "write_failed" | "parse_error" | "refused_loose_permissions"
        )
    });
    let event = Event {
        at_ms: telemetry::now_ms(),
        command: "repair-front-door".into(),
        name: "-".into(),
        outcome: if failed { "error" } else { report.mode }.into(),
        reason: None,
        copy: None,
        key: None,
        phases_ms: BTreeMap::from([("total".to_string(), command_ms)]),
        shadowed: false,
        fallback: false,
        warnings: Vec::new(),
    };
    crate::warn_unrecorded(
        "record a front-door wiring run",
        telemetry::append(host, &event),
    );
}
