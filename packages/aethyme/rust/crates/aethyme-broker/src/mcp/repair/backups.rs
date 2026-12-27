use super::*;

pub(super) fn backup_label(target: &Target) -> String {
    let digest = Sha256::digest(target.path.to_string_lossy().as_bytes());
    let short: String = digest
        .iter()
        .take(6)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{}-{short}", target.kind.label())
}

/// Write a 0600 backup and keep the newest [`KEEP_BACKUPS`] for this file.
pub(in super::super) fn write_backup(
    directory: &Path,
    target: &Target,
    bytes: &[u8],
) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    let label = backup_label(target);
    let mut stamp = telemetry::now_ms();
    let path = loop {
        let candidate = directory.join(format!("{label}-{stamp:013}.bak"));
        if !candidate.exists() {
            break candidate;
        }
        stamp += 1;
    };
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    prune_backups(directory, &label)?;
    Ok(path)
}

pub(super) fn prune_backups(directory: &Path, label: &str) -> std::io::Result<()> {
    let prefix = format!("{label}-");
    let mut names: Vec<String> = std::fs::read_dir(directory)?
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .filter(|name| name.starts_with(&prefix) && name.ends_with(".bak"))
        .collect();
    names.sort();
    let excess = names.len().saturating_sub(KEEP_BACKUPS);
    for name in &names[..excess] {
        std::fs::remove_file(directory.join(name))?;
    }
    Ok(())
}

/// Record a run in `events.jsonl` (counts and timings only).
pub fn record(host: &Path, report: &Report, command_ms: u64) {
    let outcome = if report.files.iter().any(|file| file.state == "contended") {
        "contended"
    } else if report.repaired > 0 {
        "repaired"
    } else if report.matched > 0 {
        "matched"
    } else {
        "no_op"
    };
    let mut phases: BTreeMap<String, u64> = BTreeMap::new();
    phases.insert("command_total".into(), command_ms);
    phases.insert("matched".into(), report.matched as u64);
    phases.insert("repaired".into(), report.repaired as u64);
    for file in &report.files {
        for (phase, value) in &file.phases_ms {
            *phases
                .entry(format!("{}_{phase}", file.kind.label()))
                .or_default() += value;
        }
    }
    crate::warn_unrecorded(
        "record the MCP repair event",
        telemetry::append(
            host,
            &Event {
                at_ms: telemetry::now_ms(),
                command: "repair".into(),
                name: "repair".into(),
                outcome: outcome.into(),
                reason: None,
                copy: None,
                key: None,
                phases_ms: phases,
                shadowed: false,
                fallback: false,
                warnings: Vec::new(),
            },
        ),
    );
}
