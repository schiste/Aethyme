//! The gate scope manifest at one commit.

use super::*;

pub(super) fn gates_manifest(parsed: &Parsed) -> Result<(), UsageError> {
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let checkout = crate::GitRepo::discover(&cwd)?;
    let head = parsed.head.as_deref().unwrap_or("HEAD");
    let (head_sha, gates) = crate::load_gates_at_commit(&checkout, head)?;
    let graph_policy = crate::graph_integrity::load_graph_policy_at_commit(&checkout, &head_sha)?;
    let manifest = crate::gate_scope_manifest_with_graph(&gates, &graph_policy);
    if parsed.json {
        out!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "policy_head_sha": head_sha,
                "manifest": manifest,
            }))?
        );
    } else {
        print_manifest(manifest, &head_sha);
    }
    Ok(())
}

fn print_manifest(manifest: crate::GateScopeManifest, head_sha: &str) {
    out!(
        "Gate scope manifest {} at {}",
        &manifest.manifest_sha256[..12],
        &head_sha[..12]
    );
    out!("  schema: {}", manifest.schema_version);
    out!("  gates: {}", manifest.gates.len());
    out!("  semantic suggestions enforced: false");
    out!(
        "  graph integrity: {} (policy {})",
        if manifest.graph_integrity.enforced {
            "enforced"
        } else {
            "disabled"
        },
        short_commit(&manifest.graph_integrity.policy_sha256)
    );
    for gate in manifest.gates {
        out!(
            "  [{}] {} (triggers: {}; cache: {}; timeout: {}; resources: {})",
            gate.cost,
            gate.name,
            if gate.triggers.is_empty() {
                "always".into()
            } else {
                gate.triggers.join(", ")
            },
            if gate.cache { "use" } else { "disabled" },
            gate.timeout_seconds
                .map(|seconds| format!("{seconds}s"))
                .unwrap_or_else(|| "unbounded".into()),
            gate.resources.len()
        );
    }
}
