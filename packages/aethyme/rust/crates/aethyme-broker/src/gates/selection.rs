//! Hashing, caches and selecting gates.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn gate_definition_hash(
    name: &str,
    command: &str,
    cost: i64,
    triggers: &[String],
    cache: bool,
    timeout_seconds: Option<u64>,
    resources: &[crate::HostResourceRequirement],
    resource_ttl_seconds: u64,
    resource_wait_seconds: u64,
    max_load_per_cpu: Option<f64>,
    managed_cache: Option<&ManagedGateCache>,
) -> String {
    let mut definition = serde_json::json!({
        "name": name,
        "command": command,
        "cost": cost,
        "triggers": triggers,
        "cache": cache,
        "timeout_seconds": timeout_seconds,
        "resources": resources,
        "resource_ttl_seconds": resource_ttl_seconds,
        "resource_wait_seconds": resource_wait_seconds,
        "managed_cache": managed_cache,
    });
    // Present only when set, so every gate that does not opt in keeps the
    // definition hash (and therefore the cached verdicts) it had before.
    if let Some(max) = max_load_per_cpu {
        definition["max_load_per_cpu"] = serde_json::json!(max);
    }
    let bytes =
        serde_json::to_vec(&definition).expect("gate definition contains only serializable values");
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn validate_managed_cache(cache: &ManagedGateCache) -> Result<(), String> {
    if cache.key.is_empty()
        || cache.key.len() > 64
        || !cache
            .key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        || cache.key == "."
        || cache.key == ".."
    {
        return Err("managed_cache.key must be 1-64 ASCII letters, digits, '.', '_' or '-'".into());
    }
    if cache.max_bytes == 0 {
        return Err("managed_cache.max_bytes must be positive".into());
    }
    Ok(())
}

/// Why a gate was selected: the first changed file that triggered it
/// (`None` for always-run gates). Powers `--why`.
#[derive(Debug, serde::Serialize)]
pub struct Selection<'g> {
    #[serde(serialize_with = "gate_name")]
    pub gate: &'g Gate,
    pub triggered_by: Option<String>,
    #[serde(skip)]
    pub(super) owner_paths: Vec<String>,
}

fn gate_name<S: serde::Serializer>(gate: &&Gate, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&gate.name)
}

/// Deterministic affected-gate selection for a set of changed files.
pub fn select_gates<'g>(gates: &'g [Gate], changed: &[String]) -> Vec<Selection<'g>> {
    let mut selections = Vec::new();
    for gate in gates {
        if gate.explicit_only {
            continue;
        }
        if gate.matcher.is_none() {
            selections.push(Selection {
                gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            });
            continue;
        }
        let owner_paths = changed
            .iter()
            .filter(|path| gate.matches(path))
            .cloned()
            .collect::<Vec<_>>();
        if let Some(hit) = owner_paths.first() {
            selections.push(Selection {
                gate,
                triggered_by: Some(hit.clone()),
                owner_paths,
            });
        }
    }
    selections
}
