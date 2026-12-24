use super::*;

pub(super) fn run_resolve(args: &[String]) -> u8 {
    let started = Instant::now();
    let options = match parse_options(args, &["--json", "--from-worktree", "<name>"]) {
        Ok(options) => options,
        Err(message) => {
            return report_error(json_requested(args), "usage", &message, exit_status::USAGE);
        }
    };
    let Some(name) = options.name.clone() else {
        return report_error(
            options.json,
            "usage",
            "resolve needs an entry name",
            exit_status::USAGE,
        );
    };
    let caller = match Caller::current(options.from_worktree) {
        Ok(caller) => caller,
        Err(error) => {
            return report_error(
                options.json,
                "caller_cwd_unavailable",
                &format!("the current directory is unavailable: {error}"),
                exit_status::ENVIRONMENT,
            );
        }
    };
    let phase = Instant::now();
    let loaded = load_for(&caller.cwd, Some(name.as_str()));
    let config_ms = elapsed_ms(phase);
    let Some(entry) = loaded.find(&name) else {
        let errors: Vec<String> = loaded.errors_for(&name).map(ToString::to_string).collect();
        let (code, message) = if errors.is_empty() {
            ("unknown_entry", format!("no MCP entry named {name:?}"))
        } else {
            ("invalid_entry", errors.join("; "))
        };
        record_resolve(&name, "error", Some(code), None, config_ms, started);
        return report_error(options.json, code, &message, exit_status::REFUSED);
    };
    let plan = match key::plan(entry, &caller, &GitCheckouts) {
        Ok(plan) => plan,
        Err(failure) => {
            record_resolve(&name, "error", Some(failure.code), None, config_ms, started);
            return report_error(
                options.json,
                failure.code,
                &failure.message,
                exit_status::ENVIRONMENT,
            );
        }
    };
    let change = match (
        &plan.copy.kind,
        &plan.resolution.identity,
        super::super::host_directory(),
    ) {
        (CopyKind::Stable, Some(identity), Some(directory)) => {
            Some(telemetry::compare_and_remember(
                &directory,
                &connect::record_name(entry),
                &plan.resolution.argv,
                identity,
            ))
        }
        _ => None,
    };
    let outcome = if plan.resolution.resolved {
        "resolved"
    } else {
        "unresolved"
    };
    record_resolve(
        &name,
        outcome,
        plan.resolution.reason,
        Some(&plan),
        config_ms,
        started,
    );
    if options.json {
        let mut value = serde_json::to_value(&plan).unwrap_or(Value::Null);
        if let Value::Object(map) = &mut value {
            map.insert("schema".into(), json!(RESOLVE_SCHEMA));
            map.insert("changed_since_last".into(), json!(change));
            if let Some(Value::Object(phases)) = map.get_mut("phases_ms") {
                phases.insert("config_load".into(), json!(config_ms));
            }
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&value).unwrap_or_default()
        );
    } else {
        print_plan_text(entry, &plan);
        if let Some(change) = &change
            && !change.changes.is_empty()
        {
            println!(
                "  changed since last resolution: {}",
                change.changes.join(", ")
            );
        }
    }
    if plan.resolution.resolved {
        exit_status::SUCCESS
    } else {
        exit_status::ENVIRONMENT
    }
}

pub(super) fn record_resolve(
    name: &str,
    outcome: &str,
    reason: Option<&str>,
    plan: Option<&key::Plan>,
    config_ms: u64,
    started: Instant,
) {
    let Some(directory) = super::super::host_directory() else {
        return;
    };
    let mut phases: std::collections::BTreeMap<String, u64> = plan
        .map(|plan| {
            plan.phases_ms
                .iter()
                .map(|(name, value)| ((*name).to_string(), *value))
                .collect()
        })
        .unwrap_or_default();
    phases.insert("config_load".into(), config_ms);
    phases.insert("command_total".into(), elapsed_ms(started));
    crate::warn_unrecorded(
        "record the MCP resolve event",
        telemetry::append(
            &directory,
            &Event {
                at_ms: telemetry::now_ms(),
                command: "resolve".into(),
                name: name.to_string(),
                outcome: outcome.into(),
                reason: reason.map(str::to_string),
                copy: plan.map(|plan| plan.copy.kind.as_str().to_string()),
                key: plan.map(|plan| plan.key_short.clone()),
                phases_ms: phases,
                shadowed: false,
                fallback: false,
                warnings: Vec::new(),
            },
        ),
    );
}
