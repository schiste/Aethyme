//! The gate failures behind a rejected submission.

use super::*;

#[derive(Debug)]
pub(in super::super) struct GateFailure {
    pub(in super::super) name: String,
    pub(in super::super) tree_hash: Option<String>,
    pub(in super::super) status: String,
    pub(in super::super) failure_class: Option<String>,
    pub(in super::super) cached: bool,
}

impl GateFailure {
    pub(super) fn evidence(&self) -> String {
        let class = self
            .failure_class
            .as_deref()
            .map(|class| format!("/{class}"))
            .unwrap_or_default();
        let tree = self
            .tree_hash
            .as_deref()
            .map(|tree_hash| format!(" tree {}", short_commit(tree_hash)))
            .unwrap_or_default();
        format!(
            "gate {} status {}{}{}{}",
            self.name,
            self.status,
            class,
            if self.cached { " (cached)" } else { "" },
            tree,
        )
    }
}

pub(in super::super) fn gate_failures(details_json: Option<&str>) -> Vec<GateFailure> {
    let Some(details_json) = details_json else {
        return Vec::new();
    };
    let Ok(details) = serde_json::from_str::<serde_json::Value>(details_json) else {
        return Vec::new();
    };
    let Some(gates) = details.get("gates").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    gates
        .iter()
        .filter_map(|gate| {
            let name = gate.get("gate")?.as_str()?;
            let status = gate.get("status")?.as_str()?;
            if status == "pass" {
                return None;
            }
            Some(GateFailure {
                name: name.to_string(),
                tree_hash: gate
                    .get("tree_hash")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string),
                status: status.to_string(),
                failure_class: gate
                    .get("failure_class")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string),
                cached: gate
                    .get("cached")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect()
}
