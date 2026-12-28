//! Renewing and releasing with the grant written at acquire.

use super::*;

pub(super) fn resources_renew_release(parsed: &Parsed, action: &str) -> Result<(), UsageError> {
    let mut coordinator = crate::HostResourceCoordinator::open_default()?;
    let argument = parsed
        .positional
        .get(1)
        .ok_or_else(|| UsageError::Message(format!("resources {action} requires <grant.json>")))?;
    let path = PathBuf::from(argument);
    refuse_lease_id_argument(&coordinator, action, argument, &path)?;
    let mut grant: crate::HostResourceGrant = read_resource_json(&path)?;
    if action == "release" {
        refuse_environment_owned(&grant.lease.lease_id, "release")?;
    }
    grant.lease = if action == "renew" {
        let ttl = parsed.ttl_seconds.ok_or_else(|| {
            UsageError::Message("resources renew requires --ttl <seconds>".into())
        })?;
        let ttl =
            u64::try_from(ttl).map_err(|_| UsageError::Message("--ttl must be positive".into()))?;
        coordinator.renew(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
            ttl,
        )?
    } else {
        coordinator.release(
            &grant.lease.lease_id,
            grant.lease.generation,
            &grant.ownership_token,
        )?
    };
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&grant)?);
    } else {
        render_host_lease(&grant.lease);
    }
    Ok(())
}

fn refuse_lease_id_argument(
    coordinator: &crate::HostResourceCoordinator,
    action: &str,
    argument: &str,
    path: &Path,
) -> Result<(), UsageError> {
    // A lease id here is a natural mistake, and reporting it as a missing
    // file sends the operator looking for the wrong thing (issue #139).
    if !path.exists()
        && let Some(lease) = coordinator
            .list(false)?
            .into_iter()
            .find(|lease| lease.lease_id == argument)
    {
        return Err(UsageError::Message(format!(
            "resources {action} takes the grant JSON written at acquire, not a lease \
                 id; {argument} is a {} lease. The grant carries the ownership token that \
                 authorizes {action}, and a holder that died leaves none to reuse -- \
                 reclaim that lease instead: aethyme broker advanced resources reconcile \
                 {argument} --confirm {}",
            lease.state.as_str(),
            lease.generation,
        )));
    }
    Ok(())
}
