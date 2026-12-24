use super::*;

#[cfg(test)]
pub fn mask_url_for_tests(text: &str) -> String {
    mask_url(text)
}

pub(super) fn mask_json_value(key: &str, value: &mut Value) {
    match value {
        Value::Object(map) => {
            let mask_all = MASK_ALL_VALUES.contains(&key);
            for (child_key, child) in map.iter_mut() {
                if mask_all && child.is_string() {
                    *child = Value::String("***".into());
                } else {
                    mask_json_value(child_key, child);
                }
            }
        }
        Value::Array(items) if key == "args" => mask_args(items),
        Value::Array(items) => {
            for item in items {
                mask_json_value(key, item);
            }
        }
        Value::String(text) => *text = mask_text(text),
        _ => {}
    }
}

pub(super) fn hide_toml(value: &mut toml_edit::Value) {
    match value {
        toml_edit::Value::String(_) => *value = toml_edit::Value::from("***"),
        toml_edit::Value::Array(array) => array.iter_mut().for_each(hide_toml),
        toml_edit::Value::InlineTable(table) => {
            for (_, child) in table.iter_mut() {
                hide_toml(child);
            }
        }
        _ => {}
    }
}
