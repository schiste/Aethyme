use super::*;
use files::{inventory, publish, read};

pub(super) fn plan(old: &[u8], new: &[u8], source: &BTreeMap<String, Vec<u8>>) -> io::Result<Plan> {
    let extra_bytes = (backup_sources(source)?.len() + old.len() * 2 + new.len() + 1024) as u64;
    Ok(Plan {
        original: digest(old),
        replacement: digest(new),
        source: digest(&serde_json::to_vec(source)?),
        extra_bytes,
    })
}

pub(super) fn apply(
    root: &Path,
    approved: &Plan,
    new: &[u8],
    report: &mut Report,
) -> io::Result<()> {
    let old = read(root, "current")?;
    if plan(&old, new, &inventory(root)?)? != *approved {
        return Err(io::Error::other("stale plan"));
    }
    let available = if report.scenario == Scenario::InsufficientSpace {
        0
    } else {
        1024 * 1024
    };
    if approved.extra_bytes > available {
        report.outcome = "insufficient_space";
        return Ok(());
    }
    let records = backup_sources(&inventory(root)?)?;
    publish(root, "sources", &records)?;
    report.peak_payload_bytes += records.len() as u64;
    let mut backup = old.clone();
    if report.scenario == Scenario::CorruptBackup {
        backup[0] ^= 1;
    }
    publish(root, "backup", &backup)?;
    report.peak_payload_bytes += backup.len() as u64;
    if digest(&read(root, "backup")?) != approved.original || read(root, "sources")? != records {
        report.outcome = "backup_invalid";
        return Ok(());
    }
    report.backup_verified = true;
    let journal = serde_json::to_vec(approved)?;
    publish(root, "journal", &journal)?;
    report.peak_payload_bytes += journal.len() as u64;
    if report.scenario != Scenario::BeforeSwitch {
        if plan(&read(root, "current")?, new, &inventory(root)?)? != *approved
            || read(root, "sources")? != records
            || digest(&read(root, "backup")?) != approved.original
        {
            return Err(io::Error::other("source moved"));
        }
        publish(root, "current", new)?;
        report.peak_payload_bytes += new.len() as u64;
        if digest(&read(root, "current")?) != approved.replacement {
            return Err(io::Error::other("verification failed"));
        }
    }
    if matches!(
        report.scenario,
        Scenario::BeforeSwitch | Scenario::AfterSwitch | Scenario::Rollback
    ) {
        let start = Instant::now();
        recover(root, approved)?;
        recover(root, approved)?;
        report.recovery_us = Some(start.elapsed().as_micros());
        report.outcome = "restored";
    } else {
        report.outcome = "upgraded";
        // A rehearsal only computes eligibility. No payload is unlinked.
        report.cache_eligible_after_ms = Some(crate::clock::epoch_ms().saturating_add(86_400_000));
    }
    Ok(())
}

pub(super) fn recover(root: &Path, approved: &Plan) -> io::Result<()> {
    let _span = crate::phase_telemetry::span("knowledge_upgrade_recover");
    let journal: Plan = serde_json::from_slice(&read(root, "journal")?)?;
    let backup = read(root, "backup")?;
    if journal != *approved
        || digest(&backup) != approved.original
        || read(root, "sources")? != backup_sources(&inventory(root)?)?
        || digest(&serde_json::to_vec(&inventory(root)?)?) != approved.source
    {
        return Err(io::Error::other("unverified restore point"));
    }
    let head = digest(&read(root, "current")?);
    if head == approved.original {
        return Ok(());
    }
    if head != approved.replacement {
        return Err(io::Error::other("unowned installation"));
    }
    publish(root, "current", &backup)?;
    if read(root, "current")? != backup {
        return Err(io::Error::other("restore verification failed"));
    }
    Ok(())
}

pub(super) fn backup_sources(source: &BTreeMap<String, Vec<u8>>) -> io::Result<Vec<u8>> {
    let owned = source
        .iter()
        .filter(|(k, _)| {
            k.starts_with(".aethyme/knowledge/") || matches!(k.as_str(), "identity" | "evidence")
        })
        .collect::<BTreeMap<_, _>>();
    serde_json::to_vec(&owned).map_err(io::Error::other)
}
