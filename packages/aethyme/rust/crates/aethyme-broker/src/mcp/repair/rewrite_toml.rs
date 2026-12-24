use super::*;

pub(super) fn set_toml_value(
    table: &mut dyn toml_edit::TableLike,
    key: &str,
    new: toml_edit::Value,
) {
    match table.get_mut(key).and_then(toml_edit::Item::as_value_mut) {
        Some(value) => {
            let decor = value.decor().clone();
            *value = new;
            *value.decor_mut() = decor;
        }
        None => {
            table.insert(key, toml_edit::Item::Value(new));
        }
    }
}

pub(super) fn rewrite_toml(
    text: &str,
    changes: &[Location],
    aethyme: &str,
) -> Result<String, String> {
    let mut document: toml_edit::DocumentMut =
        text.parse().map_err(|error| toml_line(text, &error))?;
    for location in changes {
        let server = document
            .get_mut("mcp_servers")
            .and_then(toml_edit::Item::as_table_like_mut)
            .and_then(|servers| servers.get_mut(&location.server))
            .and_then(toml_edit::Item::as_table_like_mut)
            .ok_or("a server entry disappeared")?;
        set_toml_value(server, "command", toml_edit::Value::from(aethyme));
        let mut args = toml_edit::Array::new();
        for word in &location.new_args {
            args.push(word.as_str());
        }
        set_toml_value(server, "args", toml_edit::Value::Array(args));
    }
    Ok(document.to_string())
}
