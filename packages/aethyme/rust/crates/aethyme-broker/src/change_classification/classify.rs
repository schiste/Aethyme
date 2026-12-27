//! Classifying a change.

use super::*;

/// Measure one change.
pub fn classify(
    policy: &ChangeClassificationPolicy,
    inputs: &ChangeInputs,
) -> ChangeClassification {
    let mut files: Vec<&ChangedFile> = inputs.files.iter().collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files.dedup_by(|a, b| a.path == b.path);
    let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
    // Path signals look at every path the change touches: renamed-from paths
    // and any the caller read from the diff, not only the new names.
    let mut signal_path_set: BTreeSet<&str> = paths.iter().copied().collect();
    signal_path_set.extend(files.iter().filter_map(|file| file.old_path.as_deref()));
    signal_path_set.extend(inputs.extra_signal_paths.iter().map(String::as_str));
    let signal_paths: Vec<&str> = signal_path_set.into_iter().collect();

    let mut size = ChangeSize::default();
    for file in &files {
        if inputs
            .generated
            .as_ref()
            .is_some_and(|generated| generated.contains(&file.path))
        {
            size.excluded.push(ExcludedFile {
                path: file.path.clone(),
                why: "generated".into(),
            });
            continue;
        }
        if policy.excluded_from_size(&file.path) {
            size.excluded.push(ExcludedFile {
                path: file.path.clone(),
                why: "excluded_path".into(),
            });
            continue;
        }
        size.files_changed += 1;
        match (file.added, file.deleted) {
            (Some(added), Some(deleted)) => {
                size.lines_added += added;
                size.lines_deleted += deleted;
            }
            _ => size.binary.push(file.path.clone()),
        }
    }
    size.churn = size.lines_added + size.lines_deleted;

    let contract_surface = match &inputs.contract_symbols {
        None => ContractSurface::Unknown,
        Some(symbols) if symbols.is_empty() => ContractSurface::Clear,
        Some(symbols) => {
            let mut symbols = symbols.clone();
            symbols.sort();
            symbols.dedup();
            ContractSurface::Touched { symbols }
        }
    };
    let signals = RiskSignals {
        sensitive_paths: matching(&policy.sensitive_paths, &signal_paths),
        contract_surface,
        gate_policy: matching(GATE_POLICY, &signal_paths),
        workflows: matching(WORKFLOWS, &signal_paths),
        migrations: matching(&policy.migration_paths, &signal_paths),
        dependency_manifest: matching(DEPENDENCY_MANIFESTS, &signal_paths),
        from_fork: inputs.from_fork.unwrap_or(false),
        first_time_contributor: inputs.first_time_contributor.unwrap_or(false),
        authored_by_model: inputs.authored_by_model,
        unknown: {
            let mut unknown = Vec::new();
            if inputs.contract_symbols.is_none() {
                unknown.push("contract_surface".to_string());
            }
            if inputs.generated.is_none() {
                unknown.push("generated_attributes".to_string());
            }
            if inputs.from_fork.is_none() {
                unknown.push("from_fork".to_string());
            }
            if inputs.first_time_contributor.is_none() {
                unknown.push("first_time_contributor".to_string());
            }
            if !inputs.files_complete {
                for name in [
                    "sensitive_paths",
                    "gate_policy",
                    "workflows",
                    "migrations",
                    "dependency_manifest",
                ] {
                    unknown.push(name.to_string());
                }
            }
            unknown
        },
    };

    let mut reasons = Vec::new();
    let within = |bounds: SizeBounds| {
        size.files_changed <= bounds.max_files && size.churn <= bounds.max_changed_lines
    };
    let tier = if !within(policy.pr_size) {
        reasons.push(format!(
            "large: {} files and {} changed lines exceed [review] pr_size ({} files, {} lines)",
            size.files_changed,
            size.churn,
            policy.pr_size.max_files,
            policy.pr_size.max_changed_lines
        ));
        SizeTier::Large
    } else if within(policy.trivial) {
        reasons.push(format!(
            "trivial: {} files and {} changed lines are within trivial ({} files, {} lines)",
            size.files_changed,
            size.churn,
            policy.trivial.max_files,
            policy.trivial.max_changed_lines
        ));
        SizeTier::Trivial
    } else {
        reasons.push(format!(
            "normal: {} files and {} changed lines",
            size.files_changed, size.churn
        ));
        SizeTier::Normal
    };

    // High: anything that changes what others rely on, or arrives untrusted.
    // Low: dependencies, a first-time author, or sheer size. An unknown
    // contract scan does not raise the label -- that would flag every pull
    // request whenever the diff text is unavailable -- but it never counts as
    // clear for anything that relaxes review.
    let mut high = Vec::new();
    for (name, set) in [
        ("sensitive_paths", !signals.sensitive_paths.is_empty()),
        (
            "contract_surface",
            matches!(signals.contract_surface, ContractSurface::Touched { .. }),
        ),
        ("gate_policy", !signals.gate_policy.is_empty()),
        ("workflows", !signals.workflows.is_empty()),
        ("migrations", !signals.migrations.is_empty()),
        ("from_fork", signals.from_fork),
    ] {
        if set {
            high.push(name);
        }
    }
    let mut low = Vec::new();
    for (name, set) in [
        (
            "dependency_manifest",
            !signals.dependency_manifest.is_empty(),
        ),
        ("first_time_contributor", signals.first_time_contributor),
        ("large", tier == SizeTier::Large),
    ] {
        if set {
            low.push(name);
        }
    }
    let computed_risk = if !high.is_empty() {
        reasons.push(format!("risk high: {}", high.join(", ")));
        "high"
    } else if !low.is_empty() {
        reasons.push(format!("risk low: {}", low.join(", ")));
        "low"
    } else {
        "none"
    }
    .to_string();
    let risk = match &inputs.declared_risk {
        Some(declared) if risk_rank(declared) > risk_rank(&computed_risk) => {
            reasons.push(format!(
                "risk raised to `{}` by a `Risk:` declaration",
                declared.trim().to_ascii_lowercase()
            ));
            declared.trim().to_ascii_lowercase()
        }
        _ => computed_risk.clone(),
    };
    let risky = risk_rank(&risk) >= risk_rank("high");

    // Counted paths: every path the change touches, a rename's source and
    // destination both, minus what the size leaves out (generated files,
    // lockfiles, `exclude_paths`).
    let boundary = policy.boundaries.as_ref().map(|boundaries| {
        let generated = |path: &str| {
            inputs
                .generated
                .as_ref()
                .is_some_and(|generated| generated.contains(path))
        };
        let counted: Vec<String> = signal_paths
            .iter()
            .filter(|path| !generated(path) && !policy.excluded_from_size(path))
            .map(|path| path.to_string())
            .collect();
        crate::boundaries::measure(
            boundaries,
            &counted,
            inputs.files_complete,
            &inputs.boundary_evidence,
        )
    });

    ChangeClassification {
        size,
        signals,
        tier,
        computed_risk,
        risk,
        risky,
        reasons,
        thresholds: Thresholds {
            trivial: policy.trivial,
            pr_size: policy.pr_size,
        },
        boundary,
    }
}
