//! Authority and target status.

use super::*;

pub(in super::super) fn authority_status(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    if !rest.is_empty() {
        return Err(Failure::usage("authority status takes no argument flags"));
    }
    let snapshot = observe(root)?;
    let observed = authority::inspect(&snapshot).map_err(authority_error)?;
    Ok((
        json!({"schema":"aethyme.collab-authority-status/experimental-v0","observation":observed,"grants_authority":false}),
        format!("Local authority {} (observation only)\n", observed.state),
    ))
}

type TargetStatusRow = (String, Option<String>, String, Option<String>, i64);

pub(in super::super) fn target_status(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(rest, &["--target"], &[])?;
    let name = flags.one("--target")?;
    let snapshot = observe(root)?;
    require_table(&snapshot, "local_targets")?;
    let row: Option<TargetStatusRow>=snapshot.connection().query_row("SELECT issuer,active_revision,phase,resume_phase,version FROM local_targets WHERE target=?1",[name],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional().map_err(sqlite)?;
    let (issuer, revision, phase, resume, version) = row.ok_or_else(|| {
        Failure::refused(
            "target_missing",
            "target is not appointed",
            "explicitly propose a valid target first",
        )
    })?;
    Ok((
        json!({"schema":"aethyme.collab-target-status/experimental-v0","target":name,"issuer":issuer,"revision":revision,"phase":phase,"resume_phase":resume,"version":version,"grants_authority":false}),
        format!("target {name}: {phase}, version {version}\n"),
    ))
}
