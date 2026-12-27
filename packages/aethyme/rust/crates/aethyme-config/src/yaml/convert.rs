//! The typed value pass: noyalib values to `toml::Value`.

use super::*;

fn cst_query(parent: &str, key: &str) -> String {
    format!(
        "{parent}[\"{}\"]",
        key.replace('\\', "\\\\").replace('"', "\\\"")
    )
}

pub(super) fn convert_mapping(
    context: &mut Context<'_>,
    mapping: noyalib::Mapping,
    display: &str,
    query: &str,
) -> Result<toml::Table, ConfigSourceError> {
    let mut table = toml::Table::new();
    for (key, value) in mapping {
        let child_display = join_key_path(display, &key);
        let child_query = cst_query(query, &key);
        let location = context.locate(&child_query);
        if let Some(location) = location {
            context.spans.insert(child_display.clone(), location);
        }
        if key == "<<" {
            return Err(context.error(
                location,
                &child_display,
                "yaml_merge_key",
                MERGE_KEY_MESSAGE,
            ));
        }
        let converted = convert_value(context, value, &child_display, &child_query, location)?;
        table.insert(key, converted);
    }
    Ok(table)
}

pub(super) fn convert_value(
    context: &mut Context<'_>,
    value: noyalib::Value,
    display: &str,
    query: &str,
    location: Option<Location>,
) -> Result<toml::Value, ConfigSourceError> {
    Ok(match value {
        noyalib::Value::Null => {
            return Err(context.error(
                location,
                display,
                "yaml_null",
                "null is not accepted (TOML has no null); omit the key to leave it unset",
            ));
        }
        noyalib::Value::Bool(flag) => toml::Value::Boolean(flag),
        noyalib::Value::String(text) => {
            let integer = context
                .document
                .span_at(query)
                .map(|(start, end)| strip_node_properties(&context.text[start..end]))
                .map(parse_core_integer);
            match integer {
                Some(CoreInteger::InRange(integer)) => toml::Value::Integer(integer),
                Some(CoreInteger::OutOfRange) => {
                    return Err(context.error(
                        location,
                        display,
                        "yaml_integer_range",
                        "integer out of range: configuration integers are 64-bit signed, as in TOML",
                    ));
                }
                _ => toml::Value::String(text),
            }
        }
        noyalib::Value::Number(number) => match number {
            noyalib::Number::Integer(integer) => toml::Value::Integer(integer),
            noyalib::Number::Float(float) => {
                let integer = context
                    .document
                    .span_at(query)
                    .map(|(start, end)| strip_node_properties(&context.text[start..end]))
                    .map(parse_core_integer)
                    .unwrap_or_else(|| {
                        if float.fract() == 0.0 && float.abs() >= 9.223_372_036_854_776e18 {
                            CoreInteger::OutOfRange
                        } else {
                            CoreInteger::NotInteger
                        }
                    });
                match integer {
                    CoreInteger::InRange(integer) => toml::Value::Integer(integer),
                    CoreInteger::OutOfRange => {
                        return Err(context.error(
                            location,
                            display,
                            "yaml_integer_range",
                            "integer out of range: configuration integers are 64-bit signed, as in TOML",
                        ));
                    }
                    CoreInteger::NotInteger => toml::Value::Float(float),
                }
            }
            #[allow(unreachable_patterns)]
            _ => {
                return Err(context.error(
                    location,
                    display,
                    "yaml_integer_range",
                    "integer out of range: configuration integers are 64-bit signed, as in TOML",
                ));
            }
        },
        noyalib::Value::Sequence(items) => {
            let mut array = Vec::with_capacity(items.len());
            for (position, item) in items.into_iter().enumerate() {
                let item_display = join_index_path(display, position);
                let item_query = format!("{query}[{position}]");
                let item_location = context.locate(&item_query).or(location);
                if let Some(item_location) = item_location {
                    context.spans.insert(item_display.clone(), item_location);
                }
                array.push(convert_value(
                    context,
                    item,
                    &item_display,
                    &item_query,
                    item_location,
                )?);
            }
            toml::Value::Array(array)
        }
        noyalib::Value::Mapping(mapping) => {
            toml::Value::Table(convert_mapping(context, mapping, display, query)?)
        }
        noyalib::Value::Tagged(tagged) => {
            return Err(context.error(
                location,
                display,
                "yaml_tag",
                format!("YAML tags are not accepted (found `{}`)", tagged.tag()),
            ));
        }
    })
}

/// Drop a leading anchor (`&name`) from a value's source text.
pub(super) fn strip_node_properties(source: &str) -> &str {
    let mut rest = source.trim();
    while let Some(after) = rest.strip_prefix('&') {
        rest = after
            .split_once(char::is_whitespace)
            .map_or("", |(_, tail)| tail)
            .trim_start();
    }
    rest
}
