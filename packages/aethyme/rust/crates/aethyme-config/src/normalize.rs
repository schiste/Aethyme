//! Canonical, format-independent bytes.

use super::*;

impl ConfigDocument {
    /// Canonical bytes of the normalised value: identical for a TOML file and
    /// its YAML translation, so digests over configuration content do not
    /// change when only the format does.
    #[must_use]
    pub fn normalized_bytes(&self) -> Vec<u8> {
        normalized_bytes(&self.value)
    }
}

/// Canonical, format-independent bytes for a configuration value: tables with
/// sorted keys, arrays in order, scalars tagged by type.
#[must_use]
pub fn normalized_bytes(value: &toml::Value) -> Vec<u8> {
    let mut out = String::from("aethyme-config-normalized/v1\n");
    write_normalized(value, &mut out);
    out.into_bytes()
}

fn write_normalized(value: &toml::Value, out: &mut String) {
    use std::fmt::Write as _;
    match value {
        toml::Value::String(text) => {
            let _ = write!(out, "s{}:{text}", text.len());
        }
        toml::Value::Integer(number) => {
            let _ = write!(out, "i{number};");
        }
        toml::Value::Float(number) => {
            let _ = write!(out, "f{:016x};", number.to_bits());
        }
        toml::Value::Boolean(flag) => {
            let _ = write!(out, "b{};", u8::from(*flag));
        }
        toml::Value::Datetime(datetime) => {
            let text = datetime.to_string();
            let _ = write!(out, "d{}:{text}", text.len());
        }
        toml::Value::Array(items) => {
            let _ = write!(out, "a{}[", items.len());
            for item in items {
                write_normalized(item, out);
            }
            out.push(']');
        }
        toml::Value::Table(table) => {
            let mut keys: Vec<&String> = table.keys().collect();
            keys.sort();
            let _ = write!(out, "t{}{{", keys.len());
            for key in keys {
                let _ = write!(out, "k{}:{key}", key.len());
                write_normalized(&table[key.as_str()], out);
            }
            out.push('}');
        }
    }
}
