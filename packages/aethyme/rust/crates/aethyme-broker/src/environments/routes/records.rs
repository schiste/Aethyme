//! The routes of one record.

use super::{PathRoute, Route};
use crate::environments::lifecycle::{RESERVATION_GRANT, read_grant};
use crate::environments::spec::Runtime;
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord};
use std::path::Path;

pub(super) fn record_routes(
    record: &EnvironmentRecord,
    root: &Path,
    alias: Option<&str>,
) -> Vec<Route> {
    let Some(namespace) = record.namespace.clone() else {
        return Vec::new();
    };
    let grant = read_grant(root, &record.env_id, RESERVATION_GRANT);
    let domain = &record.snapshot.route_domain;
    let wake_timeout_seconds = record
        .snapshot
        .components
        .iter()
        .filter_map(|component| {
            component
                .health
                .as_ref()
                .map(|health| health.timeout_seconds)
        })
        .sum::<u64>()
        .max(30);
    let mut first = true;
    let mut routes = Vec::new();
    for component in record.snapshot.components.iter().filter(|c| c.routed) {
        let upstream = (record.phase == EnvironmentPhase::Active
            && component.runtime != Runtime::Static)
            .then(|| {
                grant.as_ref().and_then(|grant| {
                    grant
                        .lease
                        .allocations
                        .iter()
                        .find(|allocation| Some(&allocation.key) == component.port_key.as_ref())
                        .and_then(|allocation| allocation.value.parse().ok())
                })
            })
            .flatten();
        let static_dir = (component.runtime == Runtime::Static)
            .then(|| {
                record
                    .worktree_root
                    .as_ref()
                    .zip(component.serve_dir.as_ref())
                    .map(|(root, dir)| Path::new(root).join(dir))
            })
            .flatten();
        let mut paths: Vec<PathRoute> = component
            .paths
            .iter()
            .map(|path| {
                let (host, url) = if path.to.starts_with("http://") {
                    (None, Some(path.to.clone()))
                } else if let Some(shared) = path.to.strip_prefix("shared:") {
                    (
                        Some(super::super::shared::alias_host(
                            &record.repository,
                            shared,
                            domain,
                        )),
                        None,
                    )
                } else {
                    (
                        Some(format!("{}.{namespace}.{domain}", path.to).to_ascii_lowercase()),
                        None,
                    )
                };
                PathRoute {
                    prefix: path.prefix.clone(),
                    host,
                    url,
                }
            })
            .collect();
        paths.sort_by(|a, b| {
            b.prefix
                .len()
                .cmp(&a.prefix.len())
                .then(a.prefix.cmp(&b.prefix))
        });
        let mut hosts = vec![format!("{}.{namespace}.{domain}", component.name)];
        if first {
            hosts.push(format!("{namespace}.{domain}"));
            if let Some(alias) = alias {
                hosts.push(alias.to_string());
            }
            first = false;
        }
        for host in hosts {
            routes.push(Route {
                host: host.to_ascii_lowercase(),
                env_id: record.env_id.clone(),
                namespace: namespace.clone(),
                component: component.name.clone(),
                state: record.phase.as_str(),
                upstream,
                static_dir: static_dir.clone(),
                spa_fallback: component.spa_fallback,
                wake_timeout_seconds,
                paths: paths.clone(),
            });
        }
    }
    routes
}
