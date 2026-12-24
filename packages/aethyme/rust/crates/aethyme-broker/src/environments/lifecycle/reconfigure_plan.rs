//! What changes between two snapshots.

use super::Reconfigure;
use crate::environments::compile::{CompiledComponent, CompiledEnvironment};
use crate::environments::spec::Runtime;

impl Reconfigure {
    pub(super) fn new(old: &CompiledEnvironment, new: &CompiledEnvironment) -> Self {
        let in_new = |name: &str| new.components.iter().find(|c| c.name == name);
        let (mut kept, mut changed, mut removed) = (Vec::new(), Vec::new(), Vec::new());
        for component in &old.components {
            match in_new(&component.name) {
                Some(same) if same == component => kept.push(component.name.clone()),
                Some(_) => changed.push(component.name.clone()),
                None => removed.push(component.name.clone()),
            }
        }
        let added = new
            .components
            .iter()
            .filter(|c| !old.components.iter().any(|o| o.name == c.name))
            .map(|c| c.name.clone())
            .collect();
        let reservation = |s: &CompiledEnvironment| {
            let mut keys: Vec<String> = s
                .reservation_request(None, 0)
                .resources
                .into_iter()
                .map(|r| format!("{}={:?}", r.key, r.resource))
                .collect();
            keys.sort();
            keys
        };
        let environment = |s: &CompiledEnvironment| CompiledEnvironment {
            components: Vec::new(),
            reserved_port_keys: Vec::new(),
            digest: String::new(),
            source: new.source.clone(),
            ..s.clone()
        };
        Self {
            kept,
            changed,
            removed,
            added,
            same_reservation: reservation(old) == reservation(new),
            same_environment: environment(old) == environment(new),
        }
    }

    /// Only components were added: nothing running is changed or lost, so
    /// it needs no `--reconfigure`.
    pub(super) fn only_adds(&self) -> bool {
        self.changed.is_empty()
            && self.removed.is_empty()
            && !self.added.is_empty()
            && self.same_environment
            && self.same_reservation
    }
}

/// Whether recreating `component` loses data: it provisions something (a
/// database, a template) or runs in a container engine, whose volumes go
/// with it.
pub(super) fn holds_data(component: &CompiledComponent) -> bool {
    component.commands.provision.is_some()
        || component.commands.template.is_some()
        || matches!(component.runtime, Runtime::Compose | Runtime::Container)
}
