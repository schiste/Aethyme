use super::*;

pub(super) fn string_field(
    table: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<String> {
    table.get(key)?.as_str().map(str::to_owned)
}

pub(super) fn json_entries(
    servers: &serde_json::Value,
    scope: &str,
    out: &mut Vec<ServerEntry>,
) -> Option<()> {
    for (name, server) in servers.as_object()? {
        let Some(table) = server.as_object() else {
            continue;
        };
        out.push(ServerEntry {
            name: name.clone(),
            scope: scope.to_string(),
            cwd: string_field(table, "cwd"),
            command: string_field(table, "command"),
            args: table
                .get("args")
                .and_then(serde_json::Value::as_array)
                .map(|args| {
                    args.iter()
                        .map(|arg| arg.as_str().unwrap_or_default().to_string())
                        .collect()
                })
                .unwrap_or_default(),
        });
    }
    Some(())
}

pub(super) fn parse_json(text: &str) -> Option<Vec<ServerEntry>> {
    let root: serde_json::Value = serde_json::from_str(text).ok()?;
    let mut out = Vec::new();
    if let Some(servers) = root.get("mcpServers") {
        json_entries(servers, "user", &mut out);
    }
    if let Some(projects) = root.get("projects").and_then(serde_json::Value::as_object) {
        for (path, project) in projects {
            if let Some(servers) = project.get("mcpServers") {
                json_entries(servers, &format!("project:{path}"), &mut out);
            }
        }
    }
    Some(out)
}

pub(super) fn parse_codex(text: &str) -> Option<Vec<ServerEntry>> {
    let root: toml::Value = toml::from_str(text).ok()?;
    let mut out = Vec::new();
    for (name, server) in root.get("mcp_servers")?.as_table()? {
        let Some(table) = server.as_table() else {
            continue;
        };
        let text = |key: &str| table.get(key)?.as_str().map(str::to_owned);
        out.push(ServerEntry {
            name: name.clone(),
            scope: "user".into(),
            cwd: text("cwd"),
            command: text("command"),
            args: table
                .get("args")
                .and_then(toml::Value::as_array)
                .map(|args| {
                    args.iter()
                        .map(|arg| arg.as_str().unwrap_or_default().to_string())
                        .collect()
                })
                .unwrap_or_default(),
        });
    }
    Some(out)
}
