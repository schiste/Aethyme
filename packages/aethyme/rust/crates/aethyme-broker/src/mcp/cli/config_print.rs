use super::*;

/// The `args` an agent configuration passes to `aethyme`.
pub fn connect_args(entry: &Entry) -> Vec<String> {
    let mut args = vec!["mcp".to_string(), "connect".to_string(), entry.name.clone()];
    if let Some(cwd) = &entry.cwd {
        args.push("--fallback-cwd".into());
        args.push(cwd.to_string_lossy().into_owned());
    }
    args.push("--fallback".into());
    args.push("--".into());
    args.extend(entry.argv.iter().cloned());
    args
}

/// The snippet for `agent`, or why there is none.
pub fn config_snippet(agent: &str, entries: &[&Entry]) -> Result<String, String> {
    match agent {
        "codex" => {
            let mut servers = toml::Table::new();
            for entry in entries {
                let mut server = toml::Table::new();
                server.insert("command".into(), toml::Value::String("aethyme".into()));
                server.insert(
                    "args".into(),
                    toml::Value::Array(
                        connect_args(entry)
                            .into_iter()
                            .map(toml::Value::String)
                            .collect(),
                    ),
                );
                servers.insert(entry.name.clone(), toml::Value::Table(server));
            }
            let mut root = toml::Table::new();
            root.insert("mcp_servers".into(), toml::Value::Table(servers));
            toml::to_string(&root).map_err(|error| error.to_string())
        }
        "claude" => {
            let mut servers = serde_json::Map::new();
            for entry in entries {
                servers.insert(
                    entry.name.clone(),
                    json!({
                        "type": "stdio",
                        "command": "aethyme",
                        "args": connect_args(entry),
                    }),
                );
            }
            serde_json::to_string_pretty(&json!({ "mcpServers": servers }))
                .map(|text| text + "\n")
                .map_err(|error| error.to_string())
        }
        other => Err(format!("unknown agent {other:?}; use codex or claude")),
    }
}

pub(super) fn run_config_print(args: &[String]) -> u8 {
    let options = match parse_options(args, &["--agent", "--name"]) {
        Ok(options) => options,
        Err(message) => return report_error(false, "usage", &message, exit_status::USAGE),
    };
    let Some(agent) = options.agent.as_deref() else {
        return report_error(
            false,
            "usage",
            "config print needs --agent codex|claude",
            exit_status::USAGE,
        );
    };
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(error) => {
            return report_error(
                false,
                "caller_cwd_unavailable",
                &format!("the current directory is unavailable: {error}"),
                exit_status::ENVIRONMENT,
            );
        }
    };
    let loaded = load_for(&cwd, options.name.as_deref());
    let mut entries: Vec<&Entry> = Vec::new();
    for entry in &loaded.entries {
        let wanted = options
            .name
            .as_deref()
            .is_none_or(|name| name == entry.name);
        if !wanted {
            continue;
        }
        if !entry.trusted {
            eprintln!(
                "aethyme mcp: {}: skipped; the repository file is not trusted (`aethyme mcp \
                 trust`)",
                entry.name
            );
            continue;
        }
        entries.push(entry);
    }
    if entries.is_empty() {
        let message = match &options.name {
            Some(name) => format!("no valid MCP entry named {name:?}"),
            None => "no valid MCP entries are configured".to_string(),
        };
        for error in &loaded.errors {
            eprintln!("refused: {error}");
        }
        return report_error(false, "unknown_entry", &message, exit_status::REFUSED);
    }
    match config_snippet(agent, &entries) {
        Ok(snippet) => {
            print!("{snippet}");
            eprintln!(
                "aethyme mcp: printed only; paste it into the agent's configuration yourself. \
                 Keep any env settings the server already has there: they reach the fallback."
            );
            for entry in entries.iter().filter(|entry| entry.env_file.is_some()) {
                eprintln!(
                    "aethyme mcp: {}: the fallback runs the declared argv without env_file; \
                     replace it with your current command if that one loads the env file",
                    entry.name
                );
            }
            exit_status::SUCCESS
        }
        Err(message) => report_error(false, "usage", &message, exit_status::USAGE),
    }
}
