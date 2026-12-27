use super::*;

/// One server entry found in a file.
#[derive(Debug, Clone)]
pub(super) struct Server {
    pub(super) location: Location,
    pub(super) scope: String,
}

pub(super) fn servers_of(kind: TargetKind, text: &str) -> Result<Vec<Server>, String> {
    match kind {
        TargetKind::CodexToml => toml_servers(text),
        TargetKind::ClaudeUser | TargetKind::ProjectJson => json_servers(kind, text),
    }
}

pub(super) fn toml_line(text: &str, error: &toml_edit::TomlError) -> String {
    match error.span() {
        Some(span) => format!(
            "invalid TOML at line {}",
            text[..span.start.min(text.len())].matches('\n').count() + 1
        ),
        None => "invalid TOML".into(),
    }
}

pub(super) fn toml_servers(text: &str) -> Result<Vec<Server>, String> {
    let document: toml_edit::DocumentMut = text.parse().map_err(|error| toml_line(text, &error))?;
    let Some(servers) = document
        .get("mcp_servers")
        .and_then(toml_edit::Item::as_table_like)
    else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for (name, item) in servers.iter() {
        let Some(server) = item.as_table_like() else {
            continue;
        };
        let Some(command) = server.get("command").and_then(toml_edit::Item::as_str) else {
            continue;
        };
        let mut argv = vec![command.to_string()];
        if let Some(args) = server.get("args") {
            let Some(array) = args.as_array() else {
                continue;
            };
            let words: Option<Vec<String>> = array
                .iter()
                .map(|value| value.as_str().map(str::to_string))
                .collect();
            let Some(words) = words else {
                continue;
            };
            argv.extend(words);
        }
        found.push(Server {
            location: Location {
                project: None,
                server: name.to_string(),
                argv,
                new_args: Vec::new(),
            },
            scope: "user".into(),
        });
    }
    Ok(found)
}
