//! Accumulating entrypoints without duplicates.

use super::*;

mod collect;
mod relevance;
mod rust_bin;
mod sources;

pub(in crate::onboarding) use collect::collect_entrypoints;
pub(in crate::onboarding) use collect::EntrypointTuple;
pub(in crate::onboarding) use relevance::entrypoint_relevance;
pub(in crate::onboarding) use relevance::entrypoint_relevance_priority;
pub(in crate::onboarding) use rust_bin::is_rust_binary_entrypoint;
pub(in crate::onboarding) use rust_bin::rust_executable_name;
pub(in crate::onboarding) use sources::entrypoints_from_compose_file;
pub(in crate::onboarding) use sources::entrypoints_from_package_json;
pub(in crate::onboarding) use sources::entrypoints_from_procfile;

pub(in crate::onboarding) struct EntrypointAdder {
    pub(in crate::onboarding) candidates: Vec<Value>,
    pub(in crate::onboarding) seen: HashSet<(String, String)>,
}

impl EntrypointAdder {
    pub(in crate::onboarding) fn new() -> Self {
        EntrypointAdder {
            candidates: Vec::new(),
            seen: HashSet::new(),
        }
    }

    pub(in crate::onboarding) fn add(
        &mut self,
        path: &str,
        kind: &str,
        role: &str,
        reason: &str,
        confidence: &str,
    ) {
        let key = (path.to_string(), role.to_string());
        if self.seen.contains(&key) {
            return;
        }
        self.seen.insert(key);
        self.candidates.push(obj(vec![
            ("path", Value::str(path)),
            ("kind", Value::str(kind)),
            ("role", Value::str(role)),
            ("reason", Value::str(reason)),
            ("confidence", Value::str(confidence)),
        ]));
    }

    pub(in crate::onboarding) fn add_workspace(
        &mut self,
        path: &str,
        role: &str,
        reason: &str,
        workspace_root: &str,
        executable_name: Option<String>,
    ) {
        let key = (path.to_string(), role.to_string());
        if self.seen.contains(&key) {
            return;
        }
        self.seen.insert(key);
        let mut value = obj(vec![
            ("path", Value::str(path)),
            ("kind", Value::str("file")),
            ("role", Value::str(role)),
            ("reason", Value::str(reason)),
            ("confidence", Value::str("high")),
            ("workspace_root", Value::str(workspace_root)),
            (
                "provenance",
                Value::str("derived from tracked workspace source"),
            ),
        ]);
        if let Some(name) = executable_name {
            value.set("executable_name", Value::str(name));
        }
        self.candidates.push(value);
    }
}
