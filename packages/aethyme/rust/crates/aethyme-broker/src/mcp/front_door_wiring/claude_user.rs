use super::*;

pub(super) fn render_claude_user(
    text: &str,
    wiring: &Wiring,
) -> Result<(String, Vec<Change>), String> {
    let root = parse_json(text)?;
    let mut changes = Vec::new();
    let mut edits = Vec::new();
    let mut new_members: Vec<(String, Value)> = Vec::new();
    let servers = root.get("mcpServers").map(|member| &member.value);
    if let Some(node) = servers
        && !matches!(node.kind, Kind::Object(_))
    {
        return Err("mcpServers is not an object".into());
    }
    for (name, keep) in wiring.entries() {
        let url = wiring.url(&name);
        let existing = servers
            .and_then(|map| map.get(&name))
            .map(|member| &member.value);
        if !projects_with(&root, &name).is_empty() {
            changes.push(change(
                &name,
                "set_front_door_url",
                "note",
                Some("project_entry_shadows_user_entry"),
            ));
        }
        let Some(existing) = existing else {
            new_members.push((name.clone(), claude_entry(wiring, &name)));
            changes.push(change(&name, "add_front_door_url", "would_change", None));
            continue;
        };
        if !matches!(existing.kind, Kind::Object(_)) {
            changes.push(change(
                &name,
                "set_front_door_url",
                "refused",
                Some("entry_not_an_object"),
            ));
            continue;
        }
        if let Some(current) = existing.get("url").and_then(|member| member.value.as_str()) {
            if current == url {
                changes.push(change(&name, "set_front_door_url", "unchanged", None));
            } else {
                changes.push(change(
                    &name,
                    "set_front_door_url",
                    "refused",
                    Some("existing_remote_entry"),
                ));
            }
            continue;
        }
        if existing.get("command").is_none() {
            changes.push(change(
                &name,
                "set_front_door_url",
                "refused",
                Some("entry_has_no_command"),
            ));
            continue;
        }
        let repo_name = format!("{name}-repo");
        if keep {
            if servers.is_some_and(|map| map.get(&repo_name).is_some()) {
                changes.push(change(
                    &repo_name,
                    "keep_stdio_entry",
                    "unchanged",
                    Some("already_present"),
                ));
            } else {
                let kept: Value = serde_json::from_str(&text[existing.start..existing.end])
                    .map_err(|_| "an entry is not valid JSON".to_string())?;
                new_members.push((repo_name.clone(), kept));
                changes.push(change(&repo_name, "keep_stdio_entry", "would_change", None));
            }
        }
        let multiline = is_multiline(text, existing);
        let indent = json_span::line_indent(text, existing.start);
        edits.push(Edit {
            start: existing.start,
            end: existing.end,
            text: pretty(&claude_entry(wiring, &name), multiline, indent),
        });
        changes.push(change(&name, "set_front_door_url", "would_change", None));
    }
    match servers {
        Some(map) => edits.extend(append_members(text, map, &new_members)),
        None if !new_members.is_empty() => {
            edits.extend(append_members(
                text,
                &root,
                &[(
                    "mcpServers".to_string(),
                    Value::Object(new_members.into_iter().collect()),
                )],
            ));
        }
        None => {}
    }
    Ok((json_span::apply(text, edits)?, changes))
}

/// Claude project scopes that define an entry called `name`.
pub(super) fn projects_with<'a>(root: &'a Node, name: &str) -> Vec<(&'a str, &'a Node)> {
    let Some(projects) = root.get("projects") else {
        return Vec::new();
    };
    projects
        .value
        .members()
        .iter()
        .filter_map(|project| {
            let entry = project.value.get("mcpServers")?.value.get(name)?;
            Some((project.key.as_str(), &entry.value))
        })
        .collect()
}
