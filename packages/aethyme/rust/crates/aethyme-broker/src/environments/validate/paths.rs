//! Checks on component paths and dependency cycles.

use super::Collector;
use crate::environments::spec::{ComponentSpec, Engine, EnvironmentsFile, ProfileSpec};
use std::collections::{BTreeMap, BTreeSet};

/// The engine a container component resolves to from the file alone. Host
/// configuration and `AETHYME_CONTAINER_RUNTIME` may still choose at run time.
pub fn declared_engine(file: &EnvironmentsFile, component: &ComponentSpec) -> Option<Engine> {
    component.engine.or(file.engine.default)
}

/// Per-path routes (#1296): only on a routed component; each prefix an
/// absolute path, unique, outside the proxy's control namespace; each target
/// another routed component of the profile, a shared environment the profile
/// uses, or an `http://host[:port]` URL (TLS upstreams are not supported).
pub(super) fn validate_paths(
    c: &mut Collector<'_>,
    profile: &ProfileSpec,
    component: &ComponentSpec,
) {
    if component.paths.is_empty() {
        return;
    }
    let p = Some(profile.name.as_str());
    let n = Some(component.name.as_str());
    if !component.routed() {
        c.push(
            "paths_without_route",
            p,
            n,
            Some("paths"),
            "per-path routes need a routed component: they answer on its host",
            "set route = true or remove paths",
        );
    }
    let mut prefixes = BTreeSet::new();
    for (index, path) in component.paths.iter().enumerate() {
        let field = format!("paths[{index}]");
        let prefix = path.prefix.as_str();
        if !prefix.starts_with('/')
            || prefix
                .chars()
                .any(|ch| ch.is_whitespace() || ch == '?' || ch == '#')
            || prefix.starts_with("/__aethyme")
        {
            c.push(
                "invalid_path_prefix",
                p,
                n,
                Some(&format!("{field}.prefix")),
                format!("{prefix:?} is not a usable path prefix"),
                "use an absolute path such as \"/api\", outside /__aethyme",
            );
        } else if !prefixes.insert(prefix.trim_end_matches('/')) {
            c.push(
                "duplicate_path_prefix",
                p,
                n,
                Some(&format!("{field}.prefix")),
                format!("{prefix:?} is routed more than once"),
                "keep one route per prefix",
            );
        }
        let to = path.to.as_str();
        let target_error = if let Some(authority) = to.strip_prefix("http://") {
            let authority = authority.trim_end_matches('/');
            let (host, port) = authority.rsplit_once(':').unwrap_or((authority, "80"));
            (host.is_empty()
                || authority.contains('/')
                || host.contains(['@', ' '])
                || port.parse::<u16>().map_or(true, |port| port == 0))
            .then(|| format!("{to:?} is not an http://host[:port] URL"))
        } else if to.contains("://") {
            Some(format!("{to:?}: only http:// URLs are supported"))
        } else if let Some(shared) = to.strip_prefix("shared:") {
            (!profile.uses_shared.iter().any(|used| used == shared)).then(|| {
                format!("shared environment {shared:?} is not in this profile's uses_shared")
            })
        } else if to == component.name {
            Some("a path cannot route to its own component".to_string())
        } else {
            match profile.components.iter().find(|other| other.name == to) {
                None => Some(format!("{to:?} is not a component of this profile")),
                Some(other) if !other.routed() => Some(format!(
                    "{to:?} is not routed, so it has no host to forward to"
                )),
                Some(_) => None,
            }
        };
        if let Some(message) = target_error {
            c.push(
                "invalid_path_target",
                p,
                n,
                Some(&format!("{field}.to")),
                message,
                "name a routed component, shared:<name> from uses_shared, or http://host[:port]",
            );
        }
    }
}

/// The first cycle found, as a closed path (`a -> b -> a`).
pub fn find_cycle(components: &[ComponentSpec]) -> Option<Vec<String>> {
    let edges: BTreeMap<&str, Vec<&str>> = components
        .iter()
        .map(|c| {
            (
                c.name.as_str(),
                c.depends_on
                    .iter()
                    .map(String::as_str)
                    .filter(|d| *d != c.name)
                    .collect(),
            )
        })
        .collect();
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        Visiting,
        Done,
    }
    fn visit<'a>(
        node: &'a str,
        edges: &BTreeMap<&'a str, Vec<&'a str>>,
        marks: &mut BTreeMap<&'a str, Mark>,
        stack: &mut Vec<&'a str>,
    ) -> Option<Vec<String>> {
        match marks.get(node) {
            Some(Mark::Done) => return None,
            Some(Mark::Visiting) => {
                let start = stack.iter().position(|n| *n == node).unwrap_or(0);
                let mut cycle: Vec<String> = stack[start..].iter().map(|n| n.to_string()).collect();
                cycle.push(node.to_string());
                return Some(cycle);
            }
            None => {}
        }
        marks.insert(node, Mark::Visiting);
        stack.push(node);
        for next in edges.get(node).into_iter().flatten() {
            if edges.contains_key(next)
                && let Some(cycle) = visit(next, edges, marks, stack)
            {
                return Some(cycle);
            }
        }
        stack.pop();
        marks.insert(node, Mark::Done);
        None
    }
    let mut marks = BTreeMap::new();
    for node in edges.keys() {
        let mut stack = Vec::new();
        if let Some(cycle) = visit(node, &edges, &mut marks, &mut stack) {
            return Some(cycle);
        }
    }
    None
}
