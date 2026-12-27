//! Route domains and capacity pools.

use super::{Collector, valid_name};
use crate::environments::spec::{EnvironmentsFile, HostEnvironmentsFile, PoolScope, ProfileSpec};

pub(super) fn valid_route_domain(domain: &str) -> bool {
    !domain.is_empty()
        && domain.len() <= 200
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

pub(super) fn validate_pools(
    c: &mut Collector<'_>,
    file: &EnvironmentsFile,
    host: &HostEnvironmentsFile,
    host_label: &str,
) {
    for (name, pool) in &file.pools {
        let field = format!("pools.{name}");
        if !valid_name(name) {
            c.push(
                "invalid_name",
                None,
                None,
                Some(&field),
                "pool names must match [a-z][a-z0-9_-]{0,31}",
                "rename the pool",
            );
        }
        match (pool.scope, pool.limit) {
            (PoolScope::Repository, None) => c.push(
                "missing_pool_limit",
                None,
                None,
                Some(&format!("{field}.limit")),
                "a repository pool needs a limit",
                "set limit = <units>",
            ),
            (PoolScope::Repository, Some(0)) => c.push(
                "invalid_pool_limit",
                None,
                None,
                Some(&format!("{field}.limit")),
                "limit must be at least 1",
                "set limit >= 1",
            ),
            (PoolScope::Host, Some(_)) => c.push(
                "host_pool_limit_in_repository",
                None,
                None,
                Some(&format!("{field}.limit")),
                "a host pool's limit is set only in host configuration, so repositories cannot disagree about it",
                format!("remove limit here and set [pools.{name}] limit in {host_label}"),
            ),
            (PoolScope::Host, None) => match host.pools.get(name) {
                None => c.push(
                    "missing_host_pool",
                    None,
                    None,
                    Some(&field),
                    format!("host pool {name:?} has no limit in {host_label}"),
                    format!("add [pools.{name}] limit = <units> to {host_label}"),
                ),
                Some(host_pool) if host_pool.limit == 0 => c.push(
                    "invalid_pool_limit",
                    None,
                    None,
                    Some(&field),
                    format!("host pool {name:?} has limit 0 in {host_label}"),
                    "set limit >= 1",
                ),
                Some(_) => {}
            },
            (PoolScope::Repository, Some(_)) => {}
        }
    }
}

/// Resolve a profile's pool name: explicit, or the only declared pool.
pub fn profile_pool<'a>(file: &'a EnvironmentsFile, profile: &'a ProfileSpec) -> Option<&'a str> {
    profile.pool.as_deref().or_else(|| {
        (file.pools.len() == 1)
            .then(|| file.pools.keys().next().map(String::as_str))
            .flatten()
    })
}

/// A pool's effective limit, from the file or host configuration.
pub fn pool_limit(file: &EnvironmentsFile, host: &HostEnvironmentsFile, pool: &str) -> Option<u32> {
    let spec = file.pools.get(pool)?;
    match spec.scope {
        PoolScope::Repository => spec.limit,
        PoolScope::Host => host.pools.get(pool).map(|p| p.limit),
    }
}
