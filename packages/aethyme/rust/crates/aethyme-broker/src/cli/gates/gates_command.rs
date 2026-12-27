//! `broker gates`.

use super::*;

/// `broker gates`.
pub(in super::super) fn run_gates(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or(UsageError::Message(
            "gates requires an action: incidents, draft, validate, doctor, manifest, scope, affected, semantic, run, or pre-push"
                .into(),
        ))?;
    match action {
        "incidents" => run_gate_incidents(&parsed)?,
        "draft" => {
            let cwd = std::env::current_dir()
                .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
            let report = crate::init::draft_gates(&cwd)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                for check in &report.checks {
                    out!(
                        "{:<8} {}",
                        format!("{:?}", check.status).to_lowercase(),
                        check.detail
                    );
                }
            }
        }
        "validate" => {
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
        }
        "doctor" => {
            if parsed.positional.len() != 1 {
                return Err(UsageError::Message(
                    "gates doctor does not accept positional arguments".into(),
                ));
            }
            if parsed.session.is_some() || parsed.all || parsed.no_cache {
                return Err(UsageError::Message(
                    "gates doctor accepts --probe, --only <gate>, and --json; it does not use session, --all, or --no-cache"
                        .into(),
                ));
            }
            if parsed.only.is_some() && !parsed.probe {
                return Err(UsageError::Message(
                    "gates doctor --only <gate> requires --probe".into(),
                ));
            }
            let cwd = std::env::current_dir()
                .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
            let checkout = crate::GitRepo::discover(&cwd)?;
            let report = if parsed.probe {
                crate::probe_gate_quality(
                    &checkout,
                    parsed.only.as_deref(),
                    &CliGateDoctorProgress,
                )?
            } else {
                crate::inspect_gate_quality(&checkout)?
            };
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                render_gate_doctor(&report);
            }
        }
        "manifest" => {
            let cwd = std::env::current_dir()
                .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
            let checkout = crate::GitRepo::discover(&cwd)?;
            let head = parsed.head.as_deref().unwrap_or("HEAD");
            let (head_sha, gates) = crate::load_gates_at_commit(&checkout, head)?;
            let graph_policy =
                crate::graph_integrity::load_graph_policy_at_commit(&checkout, &head_sha)?;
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
        }
        "scope" => {
            let base = parsed.base.as_deref().ok_or(UsageError::Message(
                "gates scope requires --base <ref> and --head <ref>".into(),
            ))?;
            let head = parsed.head.as_deref().ok_or(UsageError::Message(
                "gates scope requires --base <ref> and --head <ref>".into(),
            ))?;
            let cwd = std::env::current_dir()
                .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
            let checkout = crate::GitRepo::discover(&cwd)?;
            let (head_sha, gates) = crate::load_gates_at_commit(&checkout, head)?;
            let graph_policy =
                crate::graph_integrity::load_graph_policy_at_commit(&checkout, &head_sha)?;
            let report = crate::evaluate_gate_scope_with_graph(
                &checkout,
                &gates,
                &graph_policy,
                base,
                head,
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Gate scope {}..{} (manifest {})",
                    &report.base_sha[..12],
                    &report.head_sha[..12],
                    &report.manifest_sha256[..12]
                );
                out!("  changed paths: {}", report.changed_paths.len());
                out!(
                    "  graph integrity: {} (policy {})",
                    if report.graph_integrity.enforced {
                        "enforced"
                    } else {
                        "disabled"
                    },
                    short_commit(&report.graph_integrity.policy_sha256)
                );
                if report.selected_gates.is_empty() {
                    out!("  selected gates: none");
                } else {
                    out!("  selected gates:");
                    for selection in report.selected_gates {
                        match selection.triggered_by {
                            Some(path) => out!("    {} ({path})", selection.gate),
                            None => out!("    {} (always)", selection.gate),
                        }
                    }
                }
                out!("  semantic suggestions: advisory, not included");
            }
        }
        "affected" => {
            let session = parsed.session.ok_or(UsageError::Message(
                "gates affected requires --session <id>".into(),
            ))?;
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let report = broker.affected_gates_with_timings(session)?;
            super::super::telemetry::set_command_metric_details(serde_json::json!({
                "phase_timings_ms": report.phase_timings_ms,
                "phase_budget_ms": report.phase_budget_ms,
                "over_budget_phases": report.over_budget_phases,
            }));
            if parsed.json {
                let selected_gates: Vec<_> = report
                    .selected_gates
                    .iter()
                    .map(|(gate, why)| serde_json::json!({"gate": gate, "triggered_by": why}))
                    .collect();
                // The bare selection array is the established `--json`
                // contract; the timing object is opt-in so existing parsers
                // keep working.
                if parsed.timings {
                    let output = serde_json::json!({
                        "selected_gates": selected_gates,
                        "phase_timings_ms": report.phase_timings_ms,
                        "phase_budget_ms": report.phase_budget_ms,
                        "over_budget_phases": report.over_budget_phases,
                    });
                    out!("{}", serde_json::to_string_pretty(&output)?);
                } else {
                    out!("{}", serde_json::to_string_pretty(&selected_gates)?);
                    if !report.over_budget_phases.is_empty() {
                        eprintln!(
                            "Warning: gates affected phase(s) exceeded the {} ms budget: {}",
                            report.phase_budget_ms,
                            report.over_budget_phases.join(", ")
                        );
                    }
                }
            } else {
                if report.selected_gates.is_empty() {
                    out!("No gates affected by this session's diff.");
                } else {
                    for (gate, why) in report.selected_gates {
                        match why {
                            Some(path) => out!("{gate}  (triggered by {path})"),
                            None => out!("{gate}  (always runs)"),
                        }
                    }
                }
                if !report.over_budget_phases.is_empty() {
                    out!(
                        "Warning: gates affected phase(s) exceeded the {} ms budget: {}",
                        report.phase_budget_ms,
                        report.over_budget_phases.join(", ")
                    );
                }
            }
        }
        "semantic" => {
            let session = parsed.session.ok_or(UsageError::Message(
                "gates semantic requires --session <id>".into(),
            ))?;
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let report = broker.semantic_gate_advice(session)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                render_semantic_gate_advice(&report);
            }
        }
        "run" if parsed.all => {
            if parsed.session.is_some() {
                return Err(UsageError::Message(
                    "gates run takes --session <id> or --all, not both".into(),
                ));
            }
            let cwd = std::env::current_dir()
                .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let policy = if parsed.no_cache {
                crate::CachePolicy::Bypass
            } else {
                crate::CachePolicy::Use
            };
            let outcomes = if let Some(gate) = parsed.only.as_deref() {
                broker.run_named_gate_for_checkout_with_policy(&cwd, gate, policy)?
            } else {
                broker.run_all_gates_with_policy(&cwd, policy)?
            };
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&outcomes)?);
            } else {
                for outcome in &outcomes {
                    out!(
                        "{:<20} {:<10} {}{} (tree {})",
                        outcome.gate,
                        gate_status_label(outcome.status, outcome.failure_class),
                        if outcome.cached { "(cached) " } else { "" },
                        outcome
                            .duration_ms
                            .map(|ms| format!("{ms}ms"))
                            .unwrap_or_default(),
                        short_commit(&outcome.tree_hash),
                    );
                    render_gate_failure_tail(outcome);
                }
            }
            // Unlike --session runs, --all is the CI entrypoint:
            // the exit code must be conclusive in --json mode too.
            if outcomes
                .iter()
                .any(|outcome| outcome.status != crate::GateStatus::Pass)
            {
                return Err(UsageError::Message("one or more gates did not pass".into()));
            }
        }
        "run" => {
            let session = parsed.session.ok_or(UsageError::Message(
                "gates run requires --session <id> (or --all)".into(),
            ))?;
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let policy = if parsed.no_cache {
                crate::CachePolicy::Bypass
            } else {
                crate::CachePolicy::Use
            };
            let outcomes = if let Some(gate) = parsed.only.as_deref() {
                broker.run_named_gate_with_policy(session, gate, policy)?
            } else {
                broker.run_gates_with_policy(session, policy)?
            };
            crate::agent_hook::knowledge::refusal::checking(session);
            crate::agent_hook::knowledge::refusal::failed(&outcomes);
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&outcomes)?);
            } else if outcomes.is_empty() {
                out!("No gates affected — nothing to run.");
            } else {
                let mut failed = false;
                for outcome in &outcomes {
                    out!(
                        "{:<20} {:<10} {}{} (tree {})",
                        outcome.gate,
                        gate_status_label(outcome.status, outcome.failure_class),
                        if outcome.cached { "(cached) " } else { "" },
                        outcome
                            .duration_ms
                            .map(|ms| format!("{ms}ms"))
                            .unwrap_or_default(),
                        short_commit(&outcome.tree_hash),
                    );
                    render_gate_failure_tail(outcome);
                    failed |= outcome.status.as_str() != "pass";
                }
                if failed {
                    return Err(UsageError::Message("one or more gates did not pass".into()));
                }
            }
        }
        "pre-push" => {
            if parsed.session.is_some() || parsed.all {
                return Err(UsageError::Message(
                    "gates pre-push does not take --session or --all; it always validates the complete pushed tree".into(),
                ));
            }
            let remote = parsed.positional.get(1).ok_or(UsageError::Message(
                "gates pre-push requires Git's <remote-name> argument".into(),
            ))?;
            if parsed.positional.len() > 3 {
                return Err(UsageError::Message(
                    "gates pre-push takes only Git's <remote-name> and optional <remote-url> arguments".into(),
                ));
            }
            let mut hook_input = String::new();
            std::io::stdin()
                .read_to_string(&mut hook_input)
                .map_err(|error| {
                    UsageError::Message(format!("cannot read pre-push stdin: {error}"))
                })?;
            let cwd = std::env::current_dir()
                .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?;
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let report = broker.run_pre_push_gates(
                &cwd,
                remote,
                &hook_input,
                if parsed.no_cache {
                    crate::CachePolicy::Bypass
                } else {
                    crate::CachePolicy::Use
                },
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else if report.plan.pushed_sha.is_none() {
                out!("Pre-push: deletion-only update; no content gates required.");
            } else {
                for outcome in &report.gate_outcomes {
                    out!(
                        "{:<20} {:<10} {}{} (tree {})",
                        outcome.gate,
                        gate_status_label(outcome.status, outcome.failure_class),
                        if outcome.cached { "(cached) " } else { "" },
                        outcome
                            .duration_ms
                            .map(|ms| format!("{ms}ms"))
                            .unwrap_or_default(),
                        short_commit(&outcome.tree_hash),
                    );
                    render_gate_failure_tail(outcome);
                }
                out!(
                    "Pre-push: verified {} for {} ref update(s) to {}.",
                    short_commit(report.plan.pushed_sha.as_deref().unwrap_or_default()),
                    report.plan.updates.len(),
                    report.plan.remote,
                );
            }
            if report
                .gate_outcomes
                .iter()
                .any(|outcome| outcome.status != crate::GateStatus::Pass)
            {
                return Err(UsageError::Message(
                    "one or more pre-push gates did not pass; failed gate names and bounded output are shown above".into(),
                ));
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown gates action {other:?} — expected incidents, draft, validate, manifest, scope, affected, semantic, run, or pre-push"
            )));
        }
    }
    Ok(())
}
