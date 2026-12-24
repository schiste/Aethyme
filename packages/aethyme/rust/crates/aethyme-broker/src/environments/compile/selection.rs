//! Restricting a snapshot to components and naming URLs.

use super::{CompiledEnvironment, snapshot_digest};
use std::collections::BTreeSet;

/// Keep the optional components in `selected`, and the optional
/// components they depend on; leave the rest out, keeping their ports
/// reserved (E20). Recomputes the digest.
pub fn select_components(compiled: &mut CompiledEnvironment, selected: &BTreeSet<String>) {
    let mut keep: BTreeSet<String> = compiled
        .components
        .iter()
        .filter(|c| !c.optional || selected.contains(&c.name))
        .map(|c| c.name.clone())
        .collect();
    // Components follow their dependencies, so one reverse pass pulls in
    // every dependency of a kept component.
    for component in compiled.components.iter().rev() {
        if keep.contains(&component.name) {
            keep.extend(component.depends_on.iter().cloned());
        }
    }
    let (kept, dropped): (Vec<_>, Vec<_>) = std::mem::take(&mut compiled.components)
        .into_iter()
        .partition(|c| keep.contains(&c.name));
    compiled.components = kept;
    compiled.reserved_port_keys = dropped
        .into_iter()
        .flat_map(|c| c.port_key.into_iter().chain(c.extra_port_keys))
        .collect();
    compiled.digest = snapshot_digest(compiled);
}

/// A listening component's URL: loopback, its port, then its `entry_path`.
pub fn component_url(port: impl std::fmt::Display, entry_path: Option<&str>) -> String {
    format!("http://127.0.0.1:{port}{}", entry_path.unwrap_or(""))
}
