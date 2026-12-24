use super::*;

// ---------------------------------------------------------------------------
// manage

pub fn run_manage(args: &[String]) -> u8 {
    let json = json_requested(args);
    match args.split_first() {
        Some((sub, rest)) if sub == "list" => manage_list(rest),
        Some((sub, rest)) if sub == "add" => manage_add(rest),
        Some((sub, rest)) if sub == "remove" => manage_remove(rest),
        _ => report_error(
            json,
            "usage",
            "use `aethyme mcp manage list|add|remove`; see `aethyme mcp --help`",
            exit_status::USAGE,
        ),
    }
}

pub(super) fn entries_json(set: &MatchSet) -> Vec<Value> {
    set.entries
        .iter()
        .map(|entry| {
            json!({
                "name": entry.name,
                "match_packages": entry.packages,
                "match_executables": entry.executables,
                "repair": entry.repair,
                "args": entry.args,
            })
        })
        .collect()
}

pub(super) fn manage_list(args: &[String]) -> u8 {
    let parsed = match parse(args, &[], &[], 0) {
        Ok(parsed) => parsed,
        Err(message) => {
            return report_error(json_requested(args), "usage", &message, exit_status::USAGE);
        }
    };
    let host = match host_or_error(parsed.json) {
        Ok(host) => host,
        Err(code) => return code,
    };
    let loaded = load_host(&host);
    let set = MatchSet::from_loaded(&loaded);
    let refused: Vec<String> = loaded.errors.iter().map(ToString::to_string).collect();
    if parsed.json {
        print_json(&json!({
            "schema": MANAGE_SCHEMA,
            "action": "list",
            "host_file": host_file(&host),
            "entries": entries_json(&set),
            "errors": loaded.errors,
        }));
        return exit_status::SUCCESS;
    }
    if set.is_empty() {
        println!("No managed MCP servers ({}).", host_file(&host).display());
    }
    for entry in &set.entries {
        println!(
            "{}: packages [{}], executables [{}], repair {}",
            entry.name,
            entry.packages.join(", "),
            entry.executables.join(", "),
            entry.repair.as_str()
        );
    }
    for error in refused {
        println!("refused: {error}");
    }
    exit_status::SUCCESS
}
