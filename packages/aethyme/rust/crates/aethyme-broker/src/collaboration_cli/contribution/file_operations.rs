//! Strict parsing of the file operations document.

use super::*;

pub(super) fn parse_file_operations(path: &str) -> Result<Vec<FileOperation>, Failure> {
    let bytes =
        super::super::read_capped(path, MAX_FILE_OPERATIONS_BYTES, "file operation document")?;
    let value = canonical_json::parse(&bytes)
        .map_err(|error| invalid_file_operations(error.to_string()))?;
    let Value::Object(document) = value else {
        return Err(invalid_file_operations("the document must be an object"));
    };
    exact_keys(
        &document,
        &["schema", "operations"],
        "file operation document",
    )?;
    if string_field(&document, "schema")? != FILE_OPERATIONS_SCHEMA {
        return Err(invalid_file_operations(format!(
            "schema must be {FILE_OPERATIONS_SCHEMA}"
        )));
    }
    let operations = match document.get("operations") {
        Some(Value::Array(operations)) => operations,
        _ => return Err(invalid_file_operations("operations must be an array")),
    };
    let mut parsed = Vec::with_capacity(operations.len());
    for (index, value) in operations.iter().enumerate() {
        let Value::Object(object) = value else {
            return Err(invalid_file_operations(format!(
                "operations[{index}] must be an object"
            )));
        };
        let kind = string_field(object, "kind")?;
        match kind {
            "rename" | "copy" => {
                exact_keys(object, &["kind", "from_hex", "to_hex"], "file operation")?;
                let from = decode_path_hex(string_field(object, "from_hex")?)?;
                let to = decode_path_hex(string_field(object, "to_hex")?)?;
                parsed.push(if kind == "rename" {
                    FileOperation::Rename { from, to }
                } else {
                    FileOperation::Copy { from, to }
                });
            }
            "split" => {
                exact_keys(object, &["kind", "from_hex", "to_hex"], "split operation")?;
                let from = decode_path_hex(string_field(object, "from_hex")?)?;
                let to_values = match object.get("to_hex") {
                    Some(Value::Array(paths)) => paths,
                    _ => {
                        return Err(invalid_file_operations(
                            "split to_hex must be an array of lowercase hex paths",
                        ));
                    }
                };
                let to = to_values
                    .iter()
                    .map(|value| match value {
                        Value::String(path) => decode_path_hex(path),
                        _ => Err(invalid_file_operations(
                            "split to_hex entries must be lowercase hex strings",
                        )),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                parsed.push(FileOperation::Split { from, to });
            }
            _ => {
                return Err(invalid_file_operations(format!(
                    "operations[{index}].kind must be rename, copy or split"
                )));
            }
        }
    }
    Ok(parsed)
}

fn exact_keys(object: &Object, required: &[&str], what: &str) -> Result<(), Failure> {
    for (name, _) in object.iter() {
        if !required.contains(&name) {
            return Err(invalid_file_operations(format!(
                "{what} has unsupported field {name:?}"
            )));
        }
    }
    for name in required {
        if object.get(name).is_none() {
            return Err(invalid_file_operations(format!(
                "{what} is missing required field {name:?}"
            )));
        }
    }
    Ok(())
}

fn string_field<'a>(object: &'a Object, name: &str) -> Result<&'a str, Failure> {
    match object.get(name) {
        Some(Value::String(value)) => Ok(value),
        _ => Err(invalid_file_operations(format!("{name} must be a string"))),
    }
}

fn decode_path_hex(text: &str) -> Result<Vec<u8>, Failure> {
    if text.is_empty() || !text.len().is_multiple_of(2) {
        return Err(invalid_file_operations(
            "path_hex must be nonempty lowercase hex with an even number of digits",
        ));
    }
    let mut decoded = Vec::with_capacity(text.len() / 2);
    for pair in text.as_bytes().as_chunks::<2>().0 {
        let high = lower_hex_nibble(pair[0]).ok_or_else(|| {
            invalid_file_operations("path_hex must contain only lowercase hexadecimal digits")
        })?;
        let low = lower_hex_nibble(pair[1]).ok_or_else(|| {
            invalid_file_operations("path_hex must contain only lowercase hexadecimal digits")
        })?;
        decoded.push((high << 4) | low);
    }
    Ok(decoded)
}
