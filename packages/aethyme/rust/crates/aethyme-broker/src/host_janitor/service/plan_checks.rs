//! Validating and loading a saved plan.

use super::*;

fn valid_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// An installed plan is authority only when it re-derives exactly.
fn validate(plan: &Plan, bytes: &[u8], home: &Path, uid: u32) -> io::Result<()> {
    if plan.schema != PLAN_SCHEMA
        || plan.home != home
        || plan.uid != uid
        || plan.label != LABEL
        || plan.directory != home.join(SERVICE_DIRECTORY)
        || plan.unit_path != home.join(UNIT_DIRECTORY).join(format!("{LABEL}.plist"))
        || plan.interval_seconds != INTERVAL_SECONDS
        || !valid_hex(&plan.generation)
        || !valid_hex(&plan.digest)
    {
        return Err(invalid(
            "installed janitor service plan does not match this user",
        ));
    }
    let rebuilt = Plan::from_runtime(home, uid, &runtime_of(plan))?;
    if rebuilt != *plan || serde_json::to_vec(plan).map_err(io::Error::other)? != bytes {
        return Err(invalid(
            "installed janitor service plan, unit or digest changed",
        ));
    }
    Ok(())
}

/// The recorded plan and its bytes, whatever became of its unit file; `None`
/// when nothing is recorded.
pub(super) fn load_record(home: &Path, uid: u32) -> io::Result<Option<(Plan, Vec<u8>)>> {
    let directory = home.join(SERVICE_DIRECTORY);
    match std::fs::symlink_metadata(directory.join(PLAN_FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        _ => {}
    }
    crate::pr_watch_service_install::lifecycle::check_directories(home, &directory, uid, true)?;
    let bytes =
        crate::pr_watch_service_install::lifecycle::checked_file(&directory.join(PLAN_FILE), uid)?;
    let plan: Plan = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    validate(&plan, &bytes, home, uid)?;
    Ok(Some((plan, bytes)))
}

/// The installed plan and its bytes; `None` when nothing is installed.
pub fn load(home: &Path, uid: u32) -> io::Result<Option<(Plan, Vec<u8>)>> {
    let Some((plan, bytes)) = load_record(home, uid)? else {
        return Ok(None);
    };
    match crate::pr_watch_service_install::existing(&plan.unit_path, uid)? {
        Some((unit, _)) if unit == plan.unit.as_bytes() => {}
        Some(_) => return Err(invalid("installed janitor service unit changed")),
        None => {
            return Err(invalid(
                "installed janitor service unit is missing; \
                 `aethyme storage janitor service plan` prints the command that reinstalls it",
            ));
        }
    }
    Ok(Some((plan, bytes)))
}
