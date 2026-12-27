//! `aethyme graph impact`.

use super::*;

pub(super) fn run_graph_impact(args: &[String]) -> u8 {
    match run_graph_impact_inner(args) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("Error: {message}");
            1
        }
    }
}

fn run_graph_impact_inner(args: &[String]) -> Result<(), String> {
    let option = |name: &str| -> Result<String, String> {
        let Some(index) = args.iter().position(|argument| argument == name) else {
            return Err(format!("graph impact requires {name} <value>"));
        };
        args.get(index + 1)
            .filter(|value| !value.starts_with('-'))
            .cloned()
            .ok_or_else(|| format!("graph impact requires {name} <value>"))
    };
    let repo = PathBuf::from(option("--repo")?);
    if !repo.is_dir() {
        return Err(format!(
            "graph impact repository is not a directory: {}",
            repo.display()
        ));
    }
    let revision = option("--revision")?;
    let diff_input = option("--diff")?;
    let diff_text = if Path::new(&diff_input).is_file() {
        std::fs::read_to_string(&diff_input)
            .map_err(|error| format!("cannot read graph impact diff {diff_input:?}: {error}"))?
    } else {
        diff_input
    };
    let changed_files = aethyme_broker::parse_diff_text(&diff_text)
        .map_err(|error| format!("invalid graph impact diff: {error}"))?;
    let patch = if aethyme_broker::looks_like_patch(&diff_text) {
        Some(
            aethyme_broker::parse_patch(&diff_text)
                .map_err(|error| format!("invalid graph impact diff: {error}"))?,
        )
    } else {
        None
    };
    let mode = if let Some(index) = args.iter().position(|argument| argument == "--mode") {
        let value = args
            .get(index + 1)
            .ok_or_else(|| "--mode requires calls, imports or documents".to_string())?;
        aethyme_broker::GraphImpactMode::parse(value)
            .ok_or_else(|| "--mode must be calls, imports or documents".to_string())?
    } else {
        aethyme_broker::GraphImpactMode::Calls
    };
    let budget = if let Some(index) = args.iter().position(|argument| argument == "--budget") {
        args.get(index + 1)
            .ok_or_else(|| "--budget requires a positive integer".to_string())?
            .parse::<usize>()
            .map_err(|_| "--budget must be a positive integer".to_string())?
    } else {
        aethyme_broker::GRAPH_IMPACT_DEFAULT_BUDGET
    };
    let json = args
        .iter()
        .any(|argument| argument == "--json" || argument == "--json-output");
    // `graph impact` is a read-only report inside a group whose other
    // 13 subcommands never write. `Broker::open` creates `broker.db` and
    // runs the broker's write and recovery paths, so in a repository with
    // no broker merely asking for an impact report would create one; there
    // the report is evaluated against a read-only snapshot and recorded
    // nowhere. Where a broker already exists, the evaluation is recorded in
    // its append-only event log as `graph.impact_evaluated`, which needs a
    // writable open: a snapshot rejects the append.
    let main_root = aethyme_broker::GitRepo::discover(&repo)
        .and_then(|repository| repository.main_root())
        .map_err(|error| format!("cannot open repository {}: {error}", repo.display()))?;
    let report = if main_root.join(aethyme_broker::BROKER_DB_RELPATH).is_file() {
        aethyme_broker::Broker::open(&repo)
            .map_err(|error| format!("cannot open broker for {}: {error}", repo.display()))?
            .graph_impact_report_for_patch(&revision, changed_files, patch.as_ref(), mode, budget)
    } else {
        aethyme_broker::Broker::open_snapshot(&repo)
            .map_err(|error| format!("cannot open broker for {}: {error}", repo.display()))?
            .graph_impact_evaluate_for_patch(&revision, changed_files, patch.as_ref(), mode, budget)
    }
    .map_err(|error| error.to_string())?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
        );
    } else {
        println!(
            "Graph impact: {} ({}, confidence {}) at {}",
            report.status.as_str(),
            report.request.mode.as_str(),
            report.confidence.as_str(),
            &report.repository.revision[..12.min(report.repository.revision.len())]
        );
        println!(
            "Coverage: {} file(s) parsed, {} excluded, {} unsupported; languages={}",
            report.coverage.parsed_files,
            report.coverage.excluded_files,
            report.coverage.unsupported_files,
            if report.coverage.languages.is_empty() {
                "-".into()
            } else {
                report.coverage.languages.join(",")
            }
        );
        println!(
            "Impact: {} direct, {} transitive, {} {}",
            report.impact.direct.len(),
            report.impact.transitive.len(),
            match mode {
                aethyme_broker::GraphImpactMode::Calls => report.impact.callers.len(),
                aethyme_broker::GraphImpactMode::Imports => report.impact.importers.len(),
                aethyme_broker::GraphImpactMode::Documents => report.impact.documents.len(),
            },
            mode.label().to_ascii_lowercase()
        );
        if !report.impact.documents.is_empty() {
            println!("Documents: {}", report.impact.documents.join(", "));
        }
        if !report.impact.tests.is_empty() {
            println!("Tests: {}", report.impact.tests.join(", "));
        }
        if !report.impact.configs.is_empty() {
            println!("Configs: {}", report.impact.configs.join(", "));
        }
        if !report.impact.manifests.is_empty() {
            println!("Manifests: {}", report.impact.manifests.join(", "));
        }
        println!(
            "Risk hints: security={}, runtime={}, workspace={}, global_config={}",
            report.risk_hints.security_surface,
            report.risk_hints.runtime_surface,
            report.risk_hints.workspace_surface,
            report.risk_hints.global_config_surface
        );
        println!(
            "Limits: budget={}, nodes={}, depth={}, results={}, truncated={}",
            report.limits.budget,
            report.limits.max_nodes,
            report.limits.max_depth,
            report.limits.max_results,
            report.limits.truncated
        );
        for explanation in &report.explanations {
            println!("Reason: {explanation}");
        }
        if patch.is_some() {
            println!(
                "Changed symbols: {} ({:?}): {}",
                report.changed_symbols.len(),
                report.changed_symbols_status,
                report.changed_symbols_explanation
            );
        }
        println!(
            "Provenance: request={}, result={}",
            report.provenance.request_digest, report.provenance.result_digest
        );
    }
    Ok(())
}
