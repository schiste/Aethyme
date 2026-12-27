use super::*;

pub(super) fn run_status(args: &[String]) -> u8 {
    let started = Instant::now();
    let options = match parse_options(args, &["--json"]) {
        Ok(options) => options,
        Err(message) => {
            return report_error(json_requested(args), "usage", &message, exit_status::USAGE);
        }
    };
    let caller = match Caller::current(false) {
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
    let loaded = load_for(&caller.cwd, None);
    let config_ms = elapsed_ms(phase);
    let directory = super::super::host_directory();
    let counters = directory
        .as_deref()
        .map(|directory| telemetry::summarize(&telemetry::read_events(directory)))
        .unwrap_or_default();
    let phase = Instant::now();
    let plans: Vec<(&Entry, Result<key::Plan, Box<key::PlanFailure>>)> = loaded
        .entries
        .iter()
        .map(|entry| (entry, key::plan(entry, &caller, &GitCheckouts)))
        .collect();
    let plan_ms = elapsed_ms(phase);
    let phase = Instant::now();
    let hub = super::super::hub_client::query_status();
    let hub_ms = elapsed_ms(phase);
    // The hub reports keys by their first 12 characters.
    let hub_entry = |plan: &Result<key::Plan, Box<key::PlanFailure>>| -> Value {
        let (Some(hub), Ok(plan)) = (&hub, plan) else {
            return Value::Null;
        };
        let upstream = hub
            .get("upstreams")
            .and_then(Value::as_array)
            .and_then(|upstreams| {
                upstreams
                    .iter()
                    .find(|upstream| upstream.get("key_short") == Some(&json!(plan.key_short)))
            })
            .cloned();
        json!({
            "upstream": upstream,
            "counters": hub.pointer(&format!("/counters/{}", plan.key_short)),
            "unhealthy_seconds_left": hub.pointer(&format!("/unhealthy_seconds_left/{}", plan.key_short)),
        })
    };
    if options.json {
        let entries: Vec<Value> = plans
            .iter()
            .map(|(entry, plan)| {
                json!({
                    "name": entry.name,
                    "scope": entry.scope,
                    "mode": entry.mode,
                    "transport": entry.transport,
                    "flavour": entry.flavour,
                    "config_path": entry.config_path,
                    "trusted": entry.trusted,
                    "plan": plan.as_ref().ok(),
                    "plan_error": plan.as_ref().err(),
                    "counters": counters.get(&entry.name),
                    "hub": hub_entry(plan),
                })
            })
            .collect();
        let value = json!({
            "schema": STATUS_SCHEMA,
            "files": loaded.files,
            "errors": loaded.errors,
            "shadowed": loaded.shadowed,
            "repository_trust": loaded.repository_trust,
            "entries": entries,
            "hub": match &hub {
                Some(hub) => json!({
                    "state": "running",
                    "pid": hub.get("pid"),
                    "build": hub.get("build"),
                    "upstreams": hub.get("upstreams"),
                    "http_unverifiable": hub.get("http_unverifiable"),
                }),
                None => json!({"state": "not_running"}),
            },
            "events_file": directory.as_ref().map(|directory| directory.join(telemetry::EVENTS_FILE)),
            "managed": super::super::managed_cli::status_value(&loaded),
            "phases_ms": {
                "config_load": config_ms,
                "plans": plan_ms,
                "hub": hub_ms,
                "total": elapsed_ms(started),
            },
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&value).unwrap_or_default()
        );
        return exit_status::SUCCESS;
    }
    for file in &loaded.files {
        println!(
            "{} file: {} ({})",
            serde_name(&file.scope),
            file.path.display(),
            if file.present { "present" } else { "absent" }
        );
    }
    if loaded.entries.is_empty() && loaded.errors.is_empty() {
        println!("No MCP entries are configured.");
    }
    for (entry, plan) in &plans {
        if !entry.trusted {
            println!(
                "{} (repository): untrusted; `connect` refuses it",
                entry.name
            );
        }
        match plan {
            Ok(plan) => print_plan_text(entry, plan),
            Err(failure) => println!(
                "{} ({}): cannot plan: {} ({})",
                entry.name,
                scope_name(entry),
                failure.message,
                failure.code
            ),
        }
        if let Some(counters) = counters.get(&entry.name) {
            let outcomes: Vec<String> = counters
                .outcomes
                .iter()
                .map(|(outcome, count)| format!("{outcome} {count}"))
                .collect();
            println!("  recorded: {}", outcomes.join(", "));
            if !counters.failure_reasons.is_empty() {
                let reasons: Vec<String> = counters
                    .failure_reasons
                    .iter()
                    .map(|(reason, count)| format!("{reason} {count}"))
                    .collect();
                println!("  failure reasons: {}", reasons.join(", "));
            }
        }
    }
    for error in &loaded.errors {
        println!("refused: {error}");
    }
    for name in &loaded.shadowed {
        println!("ignored: the repository entry {name} (a host entry has the same name)");
    }
    if let Some(trust) = &loaded.repository_trust
        && !trust.trusted
    {
        println!(
            "untrusted: {} (run `aethyme mcp trust` after reviewing it)",
            trust.path.display()
        );
    }
    match &hub {
        Some(hub) => println!(
            "hub: running (pid {}), {} upstream(s)",
            hub.get("pid").and_then(Value::as_u64).unwrap_or(0),
            hub.get("upstreams")
                .and_then(Value::as_array)
                .map_or(0, Vec::len)
        ),
        None => println!("hub: not running (started by the first shared connect)"),
    }
    if let Some(reason) = hub
        .as_ref()
        .and_then(|hub| hub.get("http_unverifiable"))
        .and_then(Value::as_str)
    {
        println!("hub: cannot verify HTTP servers here ({reason}); they run privately");
    }
    super::super::managed_cli::print_status_text(&loaded);
    exit_status::SUCCESS
}
