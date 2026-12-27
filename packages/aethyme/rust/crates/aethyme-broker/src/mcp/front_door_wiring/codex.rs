use super::*;

pub(super) fn render_codex(text: &str, wiring: &Wiring) -> Result<(String, Vec<Change>), String> {
    let mut document: toml_edit::DocumentMut =
        text.parse().map_err(|error| toml_error(text, &error))?;
    let mut changes = Vec::new();
    if document.get("mcp_servers").is_none() && !wiring.entries().is_empty() {
        let mut table = toml_edit::Table::new();
        table.set_implicit(true);
        document.insert("mcp_servers", toml_edit::Item::Table(table));
    }
    for (name, keep) in wiring.entries() {
        let url = wiring.url(&name);
        let servers = document
            .get_mut("mcp_servers")
            .and_then(toml_edit::Item::as_table_like_mut)
            .ok_or("mcp_servers is not a table")?;
        let existing = servers.get(&name).cloned();
        let Some(existing) = existing else {
            let mut table = toml_edit::Table::new();
            fill_codex_url(&mut table, &url, wiring);
            servers.insert(&name, toml_edit::Item::Table(table));
            changes.push(change(&name, "add_front_door_url", "would_change", None));
            continue;
        };
        let Some(table) = existing.as_table_like() else {
            changes.push(change(
                &name,
                "set_front_door_url",
                "refused",
                Some("entry_not_a_table"),
            ));
            continue;
        };
        let current_url = table.get("url").and_then(toml_edit::Item::as_str);
        if let Some(current) = current_url {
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
        if table.get("command").is_none() {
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
            if servers.contains_key(&repo_name) {
                changes.push(change(
                    &repo_name,
                    "keep_stdio_entry",
                    "unchanged",
                    Some("already_present"),
                ));
            } else {
                let mut kept = existing.clone();
                if let Some(kept_table) = kept.as_table_mut() {
                    // After every table of the file, in the order it had.
                    reposition(kept_table, &mut KEPT_POSITION_BASE.clone());
                }
                servers.insert(&repo_name, kept);
                changes.push(change(&repo_name, "keep_stdio_entry", "would_change", None));
            }
        }
        let entry = servers
            .get_mut(&name)
            .and_then(toml_edit::Item::as_table_like_mut)
            .ok_or("an entry disappeared")?;
        for key in LAUNCH_KEYS {
            entry.remove(key);
        }
        fill_codex_url_like(entry, &url, wiring);
        changes.push(change(&name, "set_front_door_url", "would_change", None));
    }
    if wiring.replace_plugin_playwright {
        let plugins = document
            .entry("plugins")
            .or_insert_with(|| {
                let mut table = toml_edit::Table::new();
                table.set_implicit(true);
                toml_edit::Item::Table(table)
            })
            .as_table_like_mut()
            .ok_or("plugins is not a table")?;
        let plugin = plugins
            .entry(PLAYWRIGHT_PLUGIN)
            .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()))
            .as_table_like_mut()
            .ok_or("the Playwright plugin entry is not a table")?;
        let already_off = plugin.get("enabled").and_then(toml_edit::Item::as_bool) == Some(false);
        if already_off {
            changes.push(change(
                PLAYWRIGHT_PLUGIN,
                "disable_plugin",
                "unchanged",
                None,
            ));
        } else {
            plugin.insert("enabled", toml_edit::value(false));
            changes.push(change(
                PLAYWRIGHT_PLUGIN,
                "disable_plugin",
                "would_change",
                None,
            ));
        }
    }
    Ok((document.to_string(), changes))
}

pub(super) fn reposition(table: &mut toml_edit::Table, next: &mut usize) {
    table.set_position(*next);
    *next += 1;
    for (_, item) in table.iter_mut() {
        if let Some(child) = item.as_table_mut() {
            reposition(child, next);
        }
    }
}
