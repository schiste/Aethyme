//! Loading an installed service definition.

use super::*;

pub(in super::super) fn load(home: &Path, uuid: &str) -> io::Result<(Plan, Vec<u8>, Value)> {
    if uuid.len() != 36
        || !uuid.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
    {
        return Err(invalid("invalid repository service UUID"));
    }
    // SAFETY: geteuid reads this process identity without pointer arguments.
    let uid = unsafe { libc::geteuid() };
    if uid == 0 || !home.is_absolute() {
        return Err(invalid("service requires non-root absolute HOME"));
    }
    let home = home.canonicalize()?;
    let label = format!("com.aethyme.pr-watch.{uuid}");
    let root = home
        .join("Library/Application Support/Aethyme/watch-services")
        .join(uuid);
    check_directories(&home, &root, uid, true)?;
    let bytes = checked_file(&root.join("plan.json"), uid)?;
    let plan: Plan = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if plan.schema != "aethyme.pr-watch-service-plan/v1"
        || plan.repository_uuid != uuid
        || plan.uid != uid
        || plan.home != home
        || plan.directory != root
        || plan.label != label
        || plan.unit_path
            != home
                .join("Library/LaunchAgents")
                .join(format!("{label}.plist"))
        || !(120..=3600).contains(&plan.interval_seconds)
        || !hex(&plan.digest)
    {
        return Err(invalid(
            "installed service namespace does not match this repository and user",
        ));
    }
    // Verify the original producer's exact bytes, including older manifests
    // without optional fields. Re-serializing a newer struct changes that input.
    let text = std::str::from_utf8(&bytes).map_err(io::Error::other)?;
    let needle = format!("\"digest\":\"{}\"", plan.digest);
    if text.matches(&needle).count() != 1 {
        return Err(invalid(
            "service manifest is not the exact producer encoding",
        ));
    }
    let unsigned = text.replacen(&needle, "\"digest\":\"\"", 1);
    if format!("{:x}", Sha256::digest(unsigned.as_bytes())) != plan.digest {
        return Err(invalid(
            "service manifest digest does not match its exact bytes",
        ));
    }
    check_directories(&home, &home.join("Library/LaunchAgents"), uid, false)?;
    if checked_file(&plan.unit_path, uid)? != plan.unit.as_bytes() {
        return Err(invalid("installed service unit changed"));
    }
    Ok((plan, bytes, value))
}
