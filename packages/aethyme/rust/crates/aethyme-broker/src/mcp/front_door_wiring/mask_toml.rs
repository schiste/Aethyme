use super::*;

pub(super) fn mask_toml_value(value: &mut toml_edit::Value, key: &str) {
    match value {
        toml_edit::Value::String(text) => {
            let masked = mask_text(text.value());
            if masked != *text.value() {
                *value = toml_edit::Value::from(masked);
            }
        }
        toml_edit::Value::Array(array) if key == "args" => {
            let texts: Vec<String> = array
                .iter()
                .map(|slot| slot.as_str().unwrap_or_default().to_string())
                .collect();
            let masked = mask_arg_list(&texts);
            for (slot, text) in array.iter_mut().zip(masked) {
                if slot.is_str() {
                    *slot = toml_edit::Value::from(text);
                } else {
                    hide_toml(slot);
                }
            }
        }
        toml_edit::Value::Array(array) => {
            for slot in array.iter_mut() {
                mask_toml_value(slot, key);
            }
        }
        toml_edit::Value::InlineTable(table) => {
            let mask_all = MASK_ALL_VALUES.contains(&key);
            for (name, child) in table.iter_mut() {
                if mask_all && child.is_str() {
                    *child = toml_edit::Value::from("***");
                } else {
                    mask_toml_value(child, name.get());
                }
            }
        }
        _ => {}
    }
}

pub(super) fn mask_toml_table(table: &mut dyn toml_edit::TableLike, key: &str) {
    let mask_all = MASK_ALL_VALUES.contains(&key);
    let keys: Vec<String> = table.iter().map(|(name, _)| name.to_string()).collect();
    for name in keys {
        let Some(child) = table.get_mut(&name) else {
            continue;
        };
        if mask_all && child.as_value().is_some_and(toml_edit::Value::is_str) {
            *child = toml_edit::value("***");
        } else {
            mask_toml(child, &name);
        }
    }
}

pub(super) fn mask_toml(item: &mut toml_edit::Item, key: &str) {
    if let Some(table) = item.as_table_like_mut() {
        mask_toml_table(table, key);
    } else if let Some(tables) = item.as_array_of_tables_mut() {
        for table in tables.iter_mut() {
            mask_toml_table(table, key);
        }
    } else if let Some(value) = item.as_value_mut() {
        mask_toml_value(value, key);
    }
}
