//! Inspecting gate quality.

use super::*;

/// Inspect gate definitions and trigger coverage against the exact committed
/// HEAD. Dirty and untracked files are deliberately not inputs.
pub fn inspect_gate_quality(repo: &crate::GitRepo) -> Result<GateDoctorReport, GateDoctorError> {
    let head = repo.head_commit()?;
    let text = repo.config_toml_at_commit(&head, "gates")?.ok_or_else(|| {
        crate::GateConfigError::Missing(repo.root().join(crate::GATES_CONFIG_RELPATH))
    })?;
    let (gates, mut findings) = parse_doctor_gates(&head, &text)?;

    // #170: with no `origin` the coordination key falls back to the main
    // checkout's absolute path. That is stable across this repository's
    // worktrees, but it is not the cross-clone identity a declared pool
    // reads as, and it rotates if the checkout moves. Resolved once: it
    // costs a `git remote` call.
    let key_source = crate::gates::repository_key(repo).1;
    let tracked = repo.tracked_files_at(&head)?;
    let sources = tracked
        .iter()
        .filter(|path| is_source_path(path))
        .cloned()
        .collect::<Vec<_>>();
    let mut summaries = Vec::new();
    for gate in &gates {
        let matched = tracked.iter().filter(|path| gate.matches(path)).count();
        let matched_sources = sources.iter().filter(|path| gate.matches(path)).count();
        let percent = if tracked.is_empty() {
            0
        } else {
            ((matched * 100) / tracked.len()).min(100) as u8
        };
        summaries.push(GateDoctorGate {
            name: gate.name.clone(),
            cost: gate.cost,
            timeout_seconds: gate.timeout_seconds,
            trigger_count: gate.triggers.len(),
            matched_tracked_paths: matched,
            matched_source_paths: matched_sources,
            repository_coverage_percent: percent,
            execution_definition_hash: gate.definition_hash.clone(),
        });

        // Raised per gate, and only for a gate that actually stakes
        // something on the key: a gate declaring neither a resource pool nor
        // a managed cache loses nothing to a path-derived key, so saying so
        // would be noise.
        if key_source == crate::gates::RepositoryKeySource::MainCheckoutPath {
            let mut staked = Vec::new();
            if !gate.resources.is_empty() {
                staked.push(format!("{} declared resource(s)", gate.resources.len()));
            }
            if let Some(cache) = &gate.managed_cache {
                staked.push(format!("managed cache {:?}", cache.key));
            }
            if !staked.is_empty() {
                findings.push(finding(
                    GateDiagnosticId::OriginlessCoordinationKey,
                    Some(&gate.name),
                    GateDiagnosticSeverity::Notice,
                    GateDiagnosticConfidence::High,
                    format!(
                        "gate {:?} coordinates under a path-derived repository key",
                        gate.name
                    ),
                    vec![
                        "no `origin` remote is configured, so the coordination key is the main checkout's absolute path".into(),
                        format!("at stake: {}", staked.join(", ")),
                    ],
                    "Configure an `origin` remote, or accept that this gate shares its pool and managed cache only with checkouts of this path on this machine.",
                ));
            }
        }

        let unmatched = gate
            .triggers
            .iter()
            .filter(|trigger| !tracked.iter().any(|path| trigger_matches(trigger, path)))
            .cloned()
            .collect::<Vec<_>>();
        if !unmatched.is_empty() {
            findings.push(finding(
                GateDiagnosticId::TriggerMatchesNoTrackedPath,
                Some(&gate.name),
                GateDiagnosticSeverity::Notice,
                GateDiagnosticConfidence::High,
                format!(
                    "gate {:?} has triggers that match no tracked path",
                    gate.name
                ),
                vec![format!("unmatched triggers: {}", unmatched.join(", "))],
                "Remove stale triggers or point them at tracked repository paths.",
            ));
        }
        if gate.cost > 1 && tracked.len() >= 5 && percent >= 80 {
            findings.push(finding(
                GateDiagnosticId::ExpensiveBroadTrigger,
                Some(&gate.name),
                GateDiagnosticSeverity::Warning,
                GateDiagnosticConfidence::High,
                format!(
                    "expensive gate {:?} is triggered by most tracked files",
                    gate.name
                ),
                vec![format!(
                    "cost {} gate matches {matched}/{} tracked paths ({percent}%)",
                    gate.cost,
                    tracked.len()
                )],
                "Narrow its triggers or split a cheap targeted gate from the repository-wide gate.",
            ));
        }
    }

    let mut source_areas: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for path in &sources {
        source_areas
            .entry(source_area(path))
            .or_default()
            .push(path.clone());
    }
    for (area, paths) in source_areas {
        if !paths
            .iter()
            .any(|path| gates.iter().any(|gate| gate.matches(path)))
        {
            findings.push(finding(
                GateDiagnosticId::UncoveredSourceArea,
                None,
                GateDiagnosticSeverity::Warning,
                GateDiagnosticConfidence::High,
                format!("source area {area:?} is not covered by any gate trigger"),
                vec![format!("{area} contains {} tracked source path(s)", paths.len())],
                "Add a gate trigger for this source area or document why it is intentionally unvalidated.",
            ));
        }
    }

    // Retention is repository-local configuration rather than a committed
    // gate definition. Inspect it here because this is the other read-only
    // health surface operators use when checking whether the broker can keep
    // its runtime state bounded.
    if let Ok(root) = repo.main_root() {
        match crate::load_retention_policy_report(&root) {
            Ok(report) => {
                for warning in report.warnings {
                    findings.push(finding(
                        GateDiagnosticId::UnknownRetentionField,
                        None,
                        GateDiagnosticSeverity::Warning,
                        GateDiagnosticConfidence::High,
                        "retention configuration contains an unknown field",
                        vec![warning.to_string()],
                        "Remove or correct the named field in `.aethyme/broker.toml`, or upgrade the binary if the field is intentional.",
                    ));
                }
            }
            Err(error) => findings.push(finding(
                GateDiagnosticId::InvalidRetentionConfig,
                None,
                GateDiagnosticSeverity::Warning,
                GateDiagnosticConfidence::High,
                "retention configuration cannot be loaded",
                vec![error.to_string()],
                "Fix the named retention field in `.aethyme/broker.toml`, then rerun `aethyme broker gc plan`.",
            )),
        }

        // Placement planning is read-only: doctor can report where a slot
        // would land without creating a directory or touching a volume.
        let placement = crate::verification::plan_slot_placement(&root, "merge-sim");
        findings.extend(nested_verification_slot_finding(&placement));
    }

    sort_findings(&mut findings);
    let history = repo
        .main_root()
        .map(|root| crate::recommendations::inspect_history_recommendations(&root))
        .unwrap_or_else(|error| crate::recommendations::RecommendationInspection {
            state: "inaccessible",
            reason: Some(error.to_string()),
            recommendations: Vec::new(),
        });
    Ok(GateDoctorReport {
        schema_version: 2,
        advisory_only: true,
        source_head: head,
        tracked_file_count: tracked.len(),
        source_file_count: sources.len(),
        gates: summaries,
        findings,
        maintainer_history_state: history.state.into(),
        maintainer_history_reason: history.reason,
        maintainer_advisories: history.recommendations,
        probe: None,
    })
}
