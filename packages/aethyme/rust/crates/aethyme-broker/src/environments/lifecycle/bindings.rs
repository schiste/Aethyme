//! URLs and bindings derived from a record.

use super::{RESERVATION_GRANT, read_grant};
use crate::environments::exec::Bindings;
use crate::environments::store::EnvironmentRecord;
use crate::resources::HostResourceGrant;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// Each listening component's URL, entry path included (#1292), from the
/// environment's reservation grant. Empty when the grant is unreadable.
pub fn component_urls(root: &Path, record: &EnvironmentRecord) -> BTreeMap<String, String> {
    let mut urls = BTreeMap::new();
    let Some(grant) = read_grant(root, &record.env_id, RESERVATION_GRANT) else {
        return urls;
    };
    for allocation in &grant.lease.allocations {
        if let Some(component) = allocation.key.strip_prefix("port_") {
            let entry_path = record
                .snapshot
                .components
                .iter()
                .find(|c| c.name == component)
                .and_then(|c| c.entry_path.as_deref());
            urls.insert(
                component.to_string(),
                super::super::compile::component_url(&allocation.value, entry_path),
            );
        }
    }
    urls
}

pub(in crate::environments) fn bindings_from(
    grant: Option<&HostResourceGrant>,
    worktree: &Path,
    receipts: BTreeMap<String, Value>,
) -> Bindings {
    let mut bindings = Bindings {
        worktree: worktree.to_path_buf(),
        receipts,
        ..Bindings::default()
    };
    if let Some(grant) = grant {
        for allocation in &grant.lease.allocations {
            if allocation.key == super::super::compile::NAMESPACE_KEY {
                bindings.namespace = allocation.value.clone();
            } else if let Some(component) = allocation.key.strip_prefix("port_")
                && let Ok(port) = allocation.value.parse()
            {
                bindings.ports.insert(component.to_string(), port);
            }
        }
    }
    bindings
}
