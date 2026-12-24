use super::*;

/// Whether this file may be written in this run at all.
pub(super) fn writable_state(
    target: &Target,
    options: &Options,
) -> (&'static str, Option<&'static str>) {
    if !target.writable {
        return ("report_only", target.not_writable_reason);
    }
    // Automatic repair touches only the user-level TOML configuration; the
    // JSON files are rewritten often by their own applications and are
    // repaired only by an explicit `repair --apply`.
    if options.auto && target.kind != TargetKind::CodexToml {
        return ("report_only", Some("explicit_apply_only"));
    }
    ("would_repair", None)
}

pub(super) fn finding_state(
    target: &Target,
    found: &ManagedMatch,
    options: &Options,
) -> (&'static str, Option<&'static str>) {
    let (state, reason) = writable_state(target, options);
    if state != "would_repair" {
        return (state, reason);
    }
    if options.auto && found.repair == RepairMode::Report {
        return ("report_only", Some("repair_report"));
    }
    ("would_repair", None)
}

pub(super) fn process(
    set: &MatchSet,
    target: &Target,
    locations: &Locations,
    options: &Options,
    hook: &mut dyn FnMut(&Path, usize),
) -> FileReport {
    let mut phases = BTreeMap::new();
    let real = match real_path(&target.path, locations.home.as_deref()) {
        Ok(real) => real,
        Err(state) => return empty_report(target, state, None),
    };
    if options.apply {
        sweep_temporaries(&real);
    }
    let mut report = empty_report(target, "scanned", None);
    let mut backup_written: Option<PathBuf> = None;
    for attempt in 1..=ATTEMPTS {
        if attempt > 1 {
            backoff(attempt);
        }
        report.attempts = attempt;
        let phase = Instant::now();
        let (bytes, before, mode) = match fingerprint(&real) {
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                report.state = "absent";
                return report;
            }
            Err(_) => {
                report.state = "unreadable";
                return report;
            }
        };
        phases.insert("read", elapsed_ms(phase));
        let Ok(text) = String::from_utf8(bytes.clone()) else {
            report.state = "parse_error";
            report.detail = Some("not UTF-8".into());
            return report;
        };
        let phase = Instant::now();
        let (findings, servers, already_managed) = match plan(set, target, &text, options) {
            Ok(planned) => planned,
            Err(detail) => {
                report.state = "parse_error";
                report.detail = Some(detail);
                return report;
            }
        };
        phases.insert("plan", elapsed_ms(phase));
        report.servers = servers;
        report.already_managed = already_managed;
        report.findings = findings;
        report.phases_ms = phases.clone();
        let changes: Vec<Location> = report
            .findings
            .iter()
            .filter(|finding| finding.state == "would_repair")
            .map(|finding| finding.location.clone())
            .collect();
        if !options.apply || changes.is_empty() {
            return report;
        }
        let phase = Instant::now();
        let new_text = match rewrite(
            target.kind,
            &text,
            &changes,
            &options.aethyme.to_string_lossy(),
        ) {
            Ok(new_text) => new_text,
            Err(detail) => {
                report.state = "parse_error";
                report.detail = Some(detail);
                return report;
            }
        };
        // The result must parse and every changed entry must now be a connect.
        let verified = servers_of(target.kind, &new_text).is_ok_and(|after| {
            changes.iter().all(|location| {
                after.iter().any(|server| {
                    server.location.server == location.server
                        && server.location.project == location.project
                        && is_connect(&server.location.argv)
                })
            })
        });
        if !verified {
            report.state = "write_failed";
            report.detail = Some("the rewritten file did not verify; nothing written".into());
            return report;
        }
        phases.insert("rewrite", elapsed_ms(phase));
        if backup_written.is_none() {
            let phase = Instant::now();
            match write_backup(&options.backup_dir, target, &bytes) {
                Ok(path) => backup_written = Some(path),
                Err(error) => {
                    report.state = "write_failed";
                    report.detail = Some(format!("cannot write the backup: {error}"));
                    return report;
                }
            }
            phases.insert("backup", elapsed_ms(phase));
        }
        report.backup.clone_from(&backup_written);
        let phase = Instant::now();
        match swap(&real, new_text.as_bytes(), mode, &before, &mut || {
            hook(&real, attempt)
        }) {
            Ok(true) => {
                phases.insert("write", elapsed_ms(phase));
                report.phases_ms = phases;
                report.state = "repaired";
                for finding in &mut report.findings {
                    if finding.state == "would_repair" {
                        finding.state = "repaired";
                    }
                }
                return report;
            }
            Ok(false) => continue,
            Err(error) => {
                report.state = "write_failed";
                report.detail = Some(error.to_string());
                return report;
            }
        }
    }
    report.state = "contended";
    for finding in &mut report.findings {
        if finding.state == "would_repair" {
            finding.state = "contended";
        }
    }
    report
}
