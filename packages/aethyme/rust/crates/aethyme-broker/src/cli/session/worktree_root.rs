//! `broker advanced worktree-root`.

use super::*;

/// `broker advanced worktree-root`.
pub(in super::super) fn run_worktree_root(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.is_empty() {
        if parsed.confirm.is_some() {
            return Err(UsageError::Message(
                "worktree-root status does not accept --confirm".into(),
            ));
        }
        let broker = open_broker(parsed.read_only_snapshot)?;
        let plan = broker.worktree_root_plan()?;
        return display_worktree_root_plan(&plan, parsed.json);
    }
    if parsed.positional.len() == 2 && parsed.positional[0] == "recovery" {
        if parsed.read_only_snapshot {
            return Err(UsageError::Message(
                "worktree-root recovery requires the current writable repository database, not a compatibility snapshot".into(),
            ));
        }
        match parsed.positional[1].as_str() {
            "plan" => {
                if parsed.confirm.is_some() {
                    return Err(UsageError::Message(
                        "worktree-root recovery plan does not accept --confirm".into(),
                    ));
                }
                let broker = open_broker_for_explicit_worktree_root_recovery()?;
                let plan = broker.fresh_worktree_root_recovery_plan()?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&plan)?);
                } else {
                    out!("Fresh worktree-root recovery plan");
                    out!("Repository: {}", plan.repository_root.display());
                    out!(
                        "Exact root: {} ({:?})",
                        plan.worktree_root.display(),
                        plan.layout
                    );
                    out!("Root source: {}", plan.source.as_str());
                    out!("Registry state: {:?}", plan.registry.state);
                    out!("Applicable: {}", plan.can_apply);
                    if let Some(reason) = &plan.refusal {
                        out!("Refusal: {reason}");
                    }
                    out!("Plan digest: {}", plan.digest);
                    out!(
                        "Apply only after reviewing this exact recovery plan: aethyme broker advanced worktree-root recovery apply --confirm {}",
                        plan.digest
                    );
                }
            }
            "apply" => {
                let confirm = parsed.confirm.as_deref().ok_or_else(|| {
                    UsageError::Message(
                        "worktree-root recovery apply requires --confirm <sha256> from its plan"
                            .into(),
                    )
                })?;
                let mut broker = open_broker_for_explicit_worktree_root_recovery()?;
                broker.apply_fresh_worktree_root_recovery(confirm)?;
                let binding = broker.store().repository_worktree_binding()?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&binding)?);
                } else {
                    out!(
                        "Fresh worktree-root recovery completed: {}",
                        binding
                            .worktree_root
                            .as_deref()
                            .unwrap_or(Path::new("<unknown>"))
                            .display()
                    );
                }
            }
            _ => {
                return Err(UsageError::Message(
                    "worktree-root recovery action must be plan or apply".into(),
                ));
            }
        }
        return Ok(());
    }
    if parsed.positional.len() != 4 || parsed.positional[0] != "binding" {
        return Err(UsageError::Message(
            "usage: aethyme broker advanced worktree-root [--json] | recovery plan [--json] | recovery apply --confirm <sha256> [--json] | binding plan <exact-root> <keyed_container|direct_root> [--json] | binding apply <exact-root> <keyed_container|direct_root> --confirm <sha256> [--json]".into(),
        ));
    }
    let action = parsed.positional[1].as_str();
    if parsed.read_only_snapshot {
        return Err(UsageError::Message(
            "worktree-root binding requires the current writable repository database, not a compatibility snapshot".into(),
        ));
    }
    let root = Path::new(&parsed.positional[2]);
    let layout = match parsed.positional[3].as_str() {
        "keyed_container" => {
            crate::store::repository_binding::RepositoryWorktreeRootLayout::KeyedContainer
        }
        "direct_root" => crate::store::repository_binding::RepositoryWorktreeRootLayout::DirectRoot,
        _ => {
            return Err(UsageError::Message(
                "worktree-root binding layout must be keyed_container or direct_root".into(),
            ));
        }
    };
    match action {
        "plan" => {
            if parsed.confirm.is_some() {
                return Err(UsageError::Message(
                    "worktree-root binding plan does not accept --confirm".into(),
                ));
            }
            let broker = open_broker(false)?;
            let plan = broker.legacy_worktree_root_binding_plan(root, layout)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                out!("Legacy worktree-root binding plan");
                out!("Repository: {}", plan.repository_root.display());
                out!(
                    "Exact root: {} ({})",
                    plan.worktree_root.display(),
                    plan.layout
                );
                out!("Retained root source: {}", plan.source.as_str());
                out!("Plan digest: {}", plan.digest);
                out!(
                    "Apply only after reviewing this exact root and digest: aethyme broker advanced worktree-root binding apply {} {} --confirm {}",
                    crate::broker::shell_quote(&plan.worktree_root.to_string_lossy()),
                    plan.layout,
                    plan.digest
                );
            }
        }
        "apply" => {
            let confirm = parsed.confirm.as_deref().ok_or_else(|| {
                UsageError::Message(
                    "worktree-root binding apply requires --confirm <sha256> from its plan".into(),
                )
            })?;
            let mut broker = open_broker_for_explicit_worktree_root_recovery()?;
            broker.apply_legacy_worktree_root_binding(root, layout, confirm)?;
            if parsed.json {
                let binding = broker.store().repository_worktree_binding()?;
                out!("{}", serde_json::to_string_pretty(&binding)?);
            } else {
                out!("Legacy worktree root bound: {}", root.display());
                out!(
                    "Startup recovery will run on the next broker open after identity verification."
                );
            }
        }
        _ => {
            return Err(UsageError::Message(
                "worktree-root binding action must be plan or apply".into(),
            ));
        }
    }
    Ok(())
}

fn display_worktree_root_plan(
    plan: &crate::WorktreeRootPlan,
    as_json: bool,
) -> Result<(), UsageError> {
    if as_json {
        out!("{}", serde_json::to_string_pretty(plan)?);
    } else {
        out!("Repository: {}", plan.repository_root.display());
        out!("Repository key: {}", plan.repository_key);
        if let (Some(root), Some(source)) = (&plan.preferred_root, plan.preferred_source) {
            out!(
                "Preferred worktree root: {} ({})",
                root.display(),
                source.as_str()
            );
            out!(
                "Scanner boundary: {}",
                scanner_boundary_summary(plan.preferred_outside_repository)
            );
        } else {
            out!("Preferred worktree root: unavailable");
        }
        if let Some(reason) = &plan.preferred_unavailable_reason {
            out!("Warning: {reason}");
        }
        if let Some(fallback) = &plan.host_state_fallback_root {
            out!(
                "Default used while the configured root is unavailable: {}",
                fallback.display()
            );
        }
        out!(
            "Legacy fallback: {} (used only when host state is unavailable)",
            plan.legacy_fallback_root.display()
        );
    }
    Ok(())
}
