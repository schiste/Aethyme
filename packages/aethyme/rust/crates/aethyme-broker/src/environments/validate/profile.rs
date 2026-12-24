//! Checks on one profile.

use super::{
    Collector, env_suffix, find_cycle, pool_limit, profile_pool, valid_name, validate_component,
};
use crate::environments::spec::{EnvironmentsFile, HostEnvironmentsFile, ProfileSpec};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn validate_profile(
    c: &mut Collector<'_>,
    file: &EnvironmentsFile,
    host: &HostEnvironmentsFile,
    profile: &ProfileSpec,
) {
    let p = Some(profile.name.as_str());
    if let Some(idle) = profile.idle_seconds
        && idle < 60
    {
        c.push(
            "idle_too_short",
            p,
            None,
            Some("idle_seconds"),
            "idle thresholds under 60 seconds park environments mid-use",
            "set idle_seconds >= 60",
        );
    }
    if profile.units > 0 {
        match profile_pool(file, profile) {
            None if file.pools.is_empty() => c.push(
                "missing_pool",
                p,
                None,
                Some("pool"),
                "a profile with units needs a pool, and none is declared",
                "declare [pools.<name>] limit = N",
            ),
            None => c.push(
                "missing_pool",
                p,
                None,
                Some("pool"),
                "a profile with units must name its pool when several are declared",
                "set pool = \"<name>\"",
            ),
            Some(pool) if !file.pools.contains_key(pool) => c.push(
                "unknown_pool",
                p,
                None,
                Some("pool"),
                format!("pool {pool:?} is not declared"),
                "declare it under [pools] or name a declared pool",
            ),
            Some(pool) => {
                if let Some(limit) = pool_limit(file, host, pool)
                    && profile.units > limit
                {
                    c.push(
                        "units_exceed_limit",
                        p,
                        None,
                        Some("units"),
                        format!(
                            "units {} exceed pool {pool:?} limit {limit}; this profile could never start",
                            profile.units
                        ),
                        "lower units or raise the pool limit",
                    );
                }
            }
        }
    } else if let Some(pool) = &profile.pool
        && !file.pools.contains_key(pool)
    {
        c.push(
            "unknown_pool",
            p,
            None,
            Some("pool"),
            format!("pool {pool:?} is not declared"),
            "declare it under [pools] or remove pool",
        );
    }
    // A profile with no components is "no environment needed" (#1289):
    // the target of rules for diffs that need nothing.

    let mut names = BTreeSet::new();
    let mut suffixes: BTreeMap<String, &str> = BTreeMap::new();
    let mut listening = 0usize;
    let mut port_names: BTreeSet<String> = profile
        .components
        .iter()
        .map(|component| env_suffix(&component.name))
        .collect();
    for component in &profile.components {
        let name = component.name.as_str();
        if !valid_name(name) {
            c.push(
                "invalid_name",
                p,
                Some(name),
                Some("name"),
                "component names must match [a-z][a-z0-9_-]{0,31}",
                "rename the component",
            );
        }
        if !names.insert(name) {
            c.push(
                "duplicate_component",
                p,
                Some(name),
                Some("name"),
                "component declared more than once in this profile",
                "give each component a unique name",
            );
        }
        if let Some(other) = suffixes.insert(env_suffix(name), name)
            && other != name
        {
            c.push(
                "component_env_collision",
                p,
                Some(name),
                Some("name"),
                format!(
                    "{name:?} and {other:?} both become AETHYME_ENV_PORT_{}",
                    env_suffix(name)
                ),
                "rename one so the uppercased names differ",
            );
        }
        if component.listen {
            listening += 1;
        }
        for port in &component.ports {
            listening += 1;
            if !valid_name(port) {
                c.push(
                    "invalid_name",
                    p,
                    Some(name),
                    Some("ports"),
                    format!("invalid port name {port:?}"),
                    "use [a-z][a-z0-9_-]{0,31}",
                );
            }
            let suffix = env_suffix(&format!("{name}_{port}"));
            if !port_names.insert(suffix.clone()) {
                c.push(
                    "port_env_collision",
                    p,
                    Some(name),
                    Some("ports"),
                    format!("port variable AETHYME_ENV_PORT_{suffix} is declared more than once"),
                    "rename the component or port to make port variables unique",
                );
            }
        }
        validate_component(c, file, profile, component);
    }
    let range = usize::from(file.ports.end.saturating_sub(file.ports.start)) + 1;
    if listening > range {
        c.push(
            "port_range_too_small",
            p,
            None,
            Some("ports"),
            format!("{listening} requested ports but the port range holds {range}"),
            "widen [ports]",
        );
    }
    for component in &profile.components {
        for dependency in &component.depends_on {
            if dependency == &component.name {
                c.push(
                    "depends_on_self",
                    p,
                    Some(&component.name),
                    Some("depends_on"),
                    "a component cannot depend on itself",
                    "remove it from depends_on",
                );
            } else if !names.contains(dependency.as_str()) {
                c.push(
                    "unknown_dependency",
                    p,
                    Some(&component.name),
                    Some("depends_on"),
                    format!("{dependency:?} is not a component of this profile"),
                    "name a component of the same profile",
                );
            }
            if !component.optional
                && profile
                    .components
                    .iter()
                    .any(|other| &other.name == dependency && other.optional)
            {
                c.push(
                    "depends_on_optional",
                    p,
                    Some(&component.name),
                    Some("depends_on"),
                    format!("{dependency:?} is optional, so this component could start without it"),
                    "make this component optional too, or the dependency required",
                );
            }
        }
    }
    if let Some(cycle) = find_cycle(&profile.components) {
        c.push(
            "depends_on_cycle",
            p,
            Some(&cycle[0]),
            Some("depends_on"),
            format!("dependency cycle: {}", cycle.join(" -> ")),
            "break the cycle",
        );
    }
}
