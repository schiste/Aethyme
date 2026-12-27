use super::*;

pub(super) fn json_document(text: &str) -> Result<Node, String> {
    // The span reader is strict JSON; serde_json double-checks validity
    // (its messages carry only a line and column).
    serde_json::from_str::<serde::de::IgnoredAny>(text)
        .map_err(|error| format!("invalid JSON at line {}", error.line()))?;
    json_span::parse(text).map_err(|error| format!("invalid JSON ({error})"))
}

/// The stdio server entries of an `mcpServers` object.
pub(super) fn json_server_entries(
    map: &Node,
    project: Option<&str>,
    scope: &str,
    out: &mut Vec<Server>,
) {
    let members = map.members();
    for (index, member) in members.iter().enumerate() {
        // JSON readers keep the last of duplicate keys; so does repair.
        if members[index + 1..]
            .iter()
            .any(|later| later.key == member.key)
        {
            continue;
        }
        let server = &member.value;
        if server
            .get("type")
            .and_then(|member| member.value.as_str())
            .is_some_and(|kind| kind != "stdio")
        {
            continue;
        }
        let Some(command) = server
            .get("command")
            .and_then(|member| member.value.as_str())
        else {
            continue;
        };
        let mut argv = vec![command.to_string()];
        if let Some(args) = server.get("args") {
            let Some(words) = args.value.string_array() else {
                continue;
            };
            argv.extend(words);
        } else if command.contains(char::is_whitespace) {
            // A whole command line in `command`: read only when it is one
            // simple command.
            let Some(words) = super::super::managed::simple_command(command) else {
                continue;
            };
            argv = words;
        }
        out.push(Server {
            location: Location {
                project: project.map(str::to_string),
                server: member.key.clone(),
                argv,
                new_args: Vec::new(),
            },
            scope: scope.to_string(),
        });
    }
}

pub(super) fn json_servers(kind: TargetKind, text: &str) -> Result<Vec<Server>, String> {
    let root = json_document(text)?;
    let mut found = Vec::new();
    if let Some(map) = root.get("mcpServers") {
        json_server_entries(&map.value, None, "user", &mut found);
    }
    if kind == TargetKind::ClaudeUser
        && let Some(projects) = root.get("projects")
    {
        for (index, project) in projects.value.members().iter().enumerate() {
            if let Some(map) = project.value.get("mcpServers") {
                json_server_entries(
                    &map.value,
                    Some(&project.key),
                    &format!("project #{}", index + 1),
                    &mut found,
                );
            }
        }
    }
    Ok(found)
}
