//! The route table (#1214): which hostname reaches which environment
//! component.
//!
//! Every routed component of a live environment is reachable as
//! `<component>.<namespace>.<route_domain>`, and the profile's first routed
//! component also as `<namespace>.<route_domain>`. A route names its
//! upstream port only while the environment is `active`, and that port is
//! always the one its reservation lease allocated, so a route never points
//! at a port the environment does not hold.
//!
//! A shared environment's serving slot also answers on a stable alias host
//! (#1274), recorded in its [`ROUTE_ALIAS_FILE`]. The `serving` owner pointer
//! selects which slot's alias belongs in a route-table snapshot.
//!
//! A routed component may also send some paths elsewhere (#1296): each of
//! its routes carries `paths`, resolved here to another host in the table
//! (a component of the same environment, or a shared environment's alias
//! host) or to an external `http://` URL. The proxy picks the longest
//! matching prefix, so one address can serve a built app and forward `/api`
//! and `/ws` to a backend.

#[cfg(test)]
use super::store::{EnvironmentStore, StoreError};
use serde::Serialize;
use std::collections::BTreeSet;
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;

mod building;
mod matching;
mod records;
mod serving;
mod snapshot;

pub use building::etag;
use building::route_table_snapshot;
pub use matching::{lookup, prefix_matches, route_alias, select_path};
use records::record_routes;
use serving::{current_serving_record, shared_route_groups};
pub use snapshot::route_table;
#[cfg(test)]
use snapshot::route_table_with_observer;
#[cfg(test)]
#[cfg(test)]
pub(super) use snapshot::{route_table_with_list_hook, route_table_with_test_hook};

const SERVING_SNAPSHOT_ATTEMPTS: usize = 3;

/// In an environment's directory: the alias host its first routed
/// component also answers on, while it is a shared environment's serving
/// slot.
pub const ROUTE_ALIAS_FILE: &str = "route-alias";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Route {
    pub host: String,
    pub env_id: String,
    pub namespace: String,
    pub component: String,
    /// The environment's phase (`active`, `parked`, ...).
    pub state: &'static str,
    /// Loopback port to forward to; present only while `active`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream: Option<u16>,
    /// Directory served for a `static` component.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub static_dir: Option<PathBuf>,
    /// Serve `index.html` for missing extensionless paths (#1291).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub spa_fallback: bool,
    /// Health timeout: how long a request may be held while this wakes.
    pub wake_timeout_seconds: u64,
    /// Per-path routes of this component (#1296), longest prefix first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<PathRoute>,
}

/// Where requests under `prefix` go instead of this route: another route's
/// `host` in the same table, or an external `url`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PathRoute {
    pub prefix: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct SharedRouteGroup {
    repository: String,
    shared_name: String,
    owners: BTreeSet<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(owners: &[&str]) -> SharedRouteGroup {
        SharedRouteGroup {
            repository: "repo".into(),
            shared_name: "baseline".into(),
            owners: owners.iter().map(|owner| (*owner).to_string()).collect(),
        }
    }

    #[test]
    fn absent_pointer_fallback_requires_a_unique_exact_owner() {
        let ref_ending_in_slot_suffix = group(&["baseline@refs/heads/feature#b"]);
        assert_eq!(
            ref_ending_in_slot_suffix.default_owner().unwrap(),
            "baseline@refs/heads/feature#b"
        );

        let blue_green_pair = group(&[
            "baseline@refs/heads/feature",
            "baseline@refs/heads/feature#b",
        ]);
        assert!(blue_green_pair.default_owner().is_err());

        let ref_ending_in_slot_suffix_pair = group(&[
            "baseline@refs/heads/feature#b",
            "baseline@refs/heads/feature#b#b",
        ]);
        assert!(ref_ending_in_slot_suffix_pair.default_owner().is_err());

        let ambiguous_refs = group(&["baseline@refs/heads/feature", "baseline@refs/heads/other"]);
        assert!(ambiguous_refs.default_owner().is_err());
    }

    /// #1296: the longest matching prefix wins, whatever the declared
    /// order. (Segment boundaries: `per_path_routes_share_one_address`.)
    #[test]
    fn the_longest_matching_prefix_selects_the_path_route() {
        let path = |prefix: &str| PathRoute {
            prefix: prefix.into(),
            host: Some(format!("{prefix}.host")),
            url: None,
        };
        let route = Route {
            host: "site.localhost".into(),
            env_id: "e".into(),
            namespace: "n".into(),
            component: "site".into(),
            state: "active",
            upstream: None,
            static_dir: None,
            spa_fallback: false,
            wake_timeout_seconds: 1,
            paths: vec![path("/api"), path("/api/v2")],
        };
        let selected = |request: &str| select_path(&route, request).map(|p| p.prefix.as_str());
        assert_eq!(selected("/api/v2/users"), Some("/api/v2"));
        assert_eq!(selected("/api/v1"), Some("/api"));
        assert_eq!(selected("/api?q=1"), Some("/api"));
    }
}
