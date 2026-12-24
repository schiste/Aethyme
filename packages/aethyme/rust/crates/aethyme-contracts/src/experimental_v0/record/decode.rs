//! Decoding a record against its schema.

use super::*;

impl Record {
    /// Decode `input` with the first schema whose name matches its `schema`
    /// member. The first violation found is reported.
    pub fn decode(input: &[u8], schemas: &[&'static RecordSchema]) -> Result<Self, RecordError> {
        let Value::Object(object) = canonical_json::parse(input)? else {
            return Err(RecordError::NotAnObject);
        };
        let schema_name = match object.get("schema") {
            Some(Value::String(name)) => name,
            Some(_) => {
                return Err(RecordError::WrongType {
                    field: "schema".into(),
                });
            }
            None => {
                return Err(RecordError::MissingField {
                    field: "schema".into(),
                });
            }
        };
        let schema = schemas
            .iter()
            .copied()
            .find(|schema| schema.name == schema_name)
            .ok_or_else(|| RecordError::UnsupportedSchema {
                schema: schema_name.clone(),
            })?;

        let mut members = Vec::with_capacity(object.len());
        // `None` drops a member whose meaning equals its absence (an empty
        // `requires`, an explicit "unknown" state), so both spellings encode,
        // and hash, as absent.
        for (name, value) in object.iter() {
            let kept = match name {
                "schema" => Some(value.clone()),
                "requires" => {
                    let set = string_set(name, value)?;
                    if let Some(missing) = set
                        .iter()
                        .find(|capability| !schema.capabilities.contains(&string_of(capability)))
                    {
                        return Err(RecordError::UnsupportedCapability {
                            capability: string_of(missing).to_string(),
                        });
                    }
                    (!set.is_empty()).then_some(Value::Array(set))
                }
                "extensions" => match value {
                    Value::Object(_) => Some(value.clone()),
                    _ => return Err(RecordError::WrongType { field: name.into() }),
                },
                _ => match schema.field(name) {
                    Some(spec) => {
                        let checked = check_field(spec, value)?;
                        let unknown_state = matches!(spec.kind, FieldKind::State(_))
                            && checked == Value::String(UNKNOWN_STATE.into());
                        (!unknown_state).then_some(checked)
                    }
                    // Not declared by this reader's schema: carried without
                    // interpretation. `requires` is what protects this
                    // reader from a field it would need to understand.
                    None => Some(value.clone()),
                },
            };
            if let Some(value) = kept {
                members.push((name.to_string(), value));
            }
        }
        if let Some(missing) = schema.fields.iter().find(|field| {
            field.required
                && !matches!(field.kind, FieldKind::State(_))
                && object.get(field.name).is_none()
        }) {
            return Err(RecordError::MissingField {
                field: missing.name.into(),
            });
        }
        let declared = match object.get("requires") {
            Some(Value::Array(set)) => set.iter().map(string_of).collect(),
            _ => Vec::new(),
        };
        if let Some(field) = schema.fields.iter().find(|field| {
            field
                .capability
                .is_some_and(|capability| !declared.contains(&capability))
                && object.get(field.name).is_some()
        }) {
            return Err(RecordError::UndeclaredCapability {
                field: field.name.into(),
                capability: field.capability.unwrap_or_default().into(),
            });
        }
        let object = Object::new(members).expect("keys came from a valid object");
        Ok(Self { schema, object })
    }
}

fn check_field(spec: &FieldSpec, value: &Value) -> Result<Value, RecordError> {
    let wrong_type = || RecordError::WrongType {
        field: spec.name.into(),
    };
    match (&spec.kind, value) {
        (FieldKind::Boolean, Value::Bool(_))
        | (FieldKind::Integer, Value::Integer(_))
        | (FieldKind::String, Value::String(_))
        | (FieldKind::State(_), Value::String(_))
        | (FieldKind::Opaque, _) => Ok(value.clone()),
        (FieldKind::DecimalString, Value::String(digits)) => {
            let canonical = !digits.is_empty()
                && digits.len() <= MAX_DECIMAL_DIGITS
                && digits.bytes().all(|b| b.is_ascii_digit())
                && (digits == "0" || !digits.starts_with('0'));
            if canonical {
                Ok(value.clone())
            } else {
                Err(RecordError::InvalidDecimal {
                    field: spec.name.into(),
                })
            }
        }
        (FieldKind::StringSet, _) => string_set(spec.name, value).map(Value::Array),
        _ => Err(wrong_type()),
    }
}

/// Validate a set of strings and return it in canonical order.
fn string_set(field: &str, value: &Value) -> Result<Vec<Value>, RecordError> {
    let Value::Array(items) = value else {
        return Err(RecordError::WrongType {
            field: field.into(),
        });
    };
    if !items.iter().all(|item| matches!(item, Value::String(_))) {
        return Err(RecordError::WrongType {
            field: field.into(),
        });
    }
    let mut items = items.clone();
    items.sort_by(|a, b| utf16_order(string_of(a), string_of(b)));
    if let Some(pair) = items.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(RecordError::DuplicateSetMember {
            field: field.into(),
            member: string_of(&pair[0]).to_string(),
        });
    }
    Ok(items)
}

pub(super) fn string_of(value: &Value) -> &str {
    match value {
        Value::String(s) => s,
        _ => unreachable!("checked to be a string"),
    }
}
