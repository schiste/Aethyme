//! Validating the gate configuration of the invoking checkout.

use super::*;

pub(super) fn gates_validate(parsed: &Parsed) -> Result<(), UsageError> {
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let checkout = crate::GitRepo::discover(&cwd)?;
    let gates = aethyme_gates_load(checkout.root())?;
    if parsed.json {
        let summary: Vec<_> = gates
            .iter()
            .map(|g| {
                serde_json::json!({
                    "name": g.name, "command": g.command,
                    "cost": g.cost, "triggers": g.triggers,
                    "explicit_only": g.explicit_only,
                    "cache": g.cache,
                    "timeout_seconds": g.timeout_seconds,
                    "resources": g.resources,
                    "resource_ttl_seconds": g.resource_ttl_seconds,
                    "resource_wait_seconds": g.resource_wait_seconds,
                    "managed_cache": g.managed_cache,
                    "definition_hash": g.definition_hash,
                })
            })
            .collect();
        out!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        print_gate_list(gates);
    }
    Ok(())
}

fn print_gate_list(gates: Vec<crate::Gate>) {
    out!("gates.toml OK — {} gate(s), cheap-first:", gates.len());
    for gate in gates {
        out!(
            "  [{}] {} — {} (triggers: {}{}{}; timeout: {}; resources: {}; definition: {})",
            gate.cost,
            gate.name,
            gate.command,
            if gate.triggers.is_empty() {
                "always".to_string()
            } else {
                gate.triggers.join(", ")
            },
            if gate.explicit_only {
                "; explicit only"
            } else {
                ""
            },
            if gate.cache { "" } else { "; cache: off" },
            gate.timeout_seconds
                .map(|seconds| format!("{seconds}s"))
                .unwrap_or_else(|| "unbounded".into()),
            gate.resources.len(),
            &gate.definition_hash[..12],
        );
    }
}
