use super::*;

pub(super) fn render_claude_settings(
    text: &str,
    wiring: &Wiring,
) -> Result<(String, Vec<Change>), String> {
    if !wiring.replace_plugin_playwright {
        return Ok((text.to_string(), Vec::new()));
    }
    let root = parse_json(text)?;
    let enabled = root.get("enabledPlugins").map(|member| &member.value);
    let mut changes = Vec::new();
    let edits = match enabled {
        Some(object) if matches!(object.kind, Kind::Object(_)) => {
            match object.get(PLAYWRIGHT_PLUGIN) {
                Some(member) => {
                    if text[member.value.start..member.value.end].trim() == "false" {
                        changes.push(change(
                            PLAYWRIGHT_PLUGIN,
                            "disable_plugin",
                            "unchanged",
                            None,
                        ));
                        Vec::new()
                    } else {
                        changes.push(change(
                            PLAYWRIGHT_PLUGIN,
                            "disable_plugin",
                            "would_change",
                            None,
                        ));
                        vec![Edit {
                            start: member.value.start,
                            end: member.value.end,
                            text: "false".into(),
                        }]
                    }
                }
                None => {
                    changes.push(change(
                        PLAYWRIGHT_PLUGIN,
                        "disable_plugin",
                        "would_change",
                        None,
                    ));
                    append_members(
                        text,
                        object,
                        &[(PLAYWRIGHT_PLUGIN.to_string(), Value::Bool(false))],
                    )
                }
            }
        }
        Some(_) => return Err("enabledPlugins is not an object".into()),
        None => {
            changes.push(change(
                PLAYWRIGHT_PLUGIN,
                "disable_plugin",
                "would_change",
                None,
            ));
            append_members(
                text,
                &root,
                &[(
                    "enabledPlugins".to_string(),
                    json!({PLAYWRIGHT_PLUGIN: false}),
                )],
            )
        }
    };
    Ok((json_span::apply(text, edits)?, changes))
}
