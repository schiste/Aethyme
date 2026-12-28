//! An installation whose unit file is gone.

use super::*;

/// Forget a recorded installation whose unit file no longer exists and whose
/// label launchd does not know, so that `install` can start over. Someone who
/// moves or empties `~/Library/LaunchAgents` leaves exactly this state, which
/// every service command refused. Returns whether a record was removed.
///
/// A loaded label or an unreadable launchd keeps the record: the service may
/// still run from the definition launchd holds.
pub(super) fn forget_lost_installation(
    home: &Path,
    uid: u32,
    label_state: impl Fn(u32, &str) -> LabelState,
) -> io::Result<bool> {
    let lost = |plan: &Plan| -> io::Result<bool> {
        Ok(
            crate::pr_watch_service_install::existing(&plan.unit_path, uid)?.is_none()
                && label_state(uid, &plan.label) == LabelState::NotLoaded,
        )
    };
    let Some((plan, bytes)) = load_record(home, uid)? else {
        return Ok(false);
    };
    if !lost(&plan)? {
        return Ok(false);
    }
    let _claim = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)?;
    // Another installer may have won the claim first.
    if load_record(home, uid)?.map(|(_, current)| current) != Some(bytes.clone()) || !lost(&plan)? {
        return Ok(false);
    }
    remove_installed(&plan, &bytes)?;
    Ok(true)
}
