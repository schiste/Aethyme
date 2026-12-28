//! Releasing a quarantined lease at a confirmed generation.

use super::*;

pub(super) fn resources_reconcile(parsed: &Parsed) -> Result<(), UsageError> {
    let mut coordinator = crate::HostResourceCoordinator::open_default()?;
    let lease_id = parsed
        .positional
        .get(1)
        .ok_or_else(|| UsageError::Message(RESOURCES_RECONCILE_USAGE.into()))?;
    let generation = parsed
        .confirm
        .as_deref()
        .ok_or_else(|| UsageError::Message(RESOURCES_RECONCILE_USAGE.into()))?
        .parse::<u64>()
        .map_err(|_| {
            UsageError::Message(format!(
                "--confirm must be the full numeric generation; {RESOURCES_RECONCILE_USAGE}"
            ))
        })?;
    refuse_environment_owned(lease_id, "reconcile")?;
    let lease = coordinator.reconcile(lease_id, generation)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&lease)?);
    } else {
        render_host_lease(&lease);
    }
    Ok(())
}
