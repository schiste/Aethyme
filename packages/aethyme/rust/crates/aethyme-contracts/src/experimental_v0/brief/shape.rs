//! Reading the brief fields and recording shape errors.

use super::*;

/// Read the brief fields through `get`, recording shape errors. In a record
/// (`in_record`), an empty list is refused: it would be a second encoding of
/// an absent one.
pub(super) fn read_fields<'a>(
    get: impl Fn(&str) -> Option<&'a Value>,
    in_record: bool,
    errors: &mut Vec<BriefError>,
) -> Brief {
    let mut brief = Brief::default();
    match get("intent") {
        Some(Value::String(text)) => brief.intent = text.clone(),
        Some(_) => errors.push(BriefError::at("intent", BriefErrorKind::WrongType)),
        None => errors.push(BriefError::at("intent", BriefErrorKind::MissingField)),
    }
    if let Some(items) = read_list("decisions", get("decisions"), in_record, errors) {
        for (index, item) in items.iter().enumerate() {
            let path = format!("decisions[{index}]");
            let Value::Object(object) = item else {
                errors.push(BriefError::at(&path, BriefErrorKind::WrongType));
                continue;
            };
            for (name, _) in object.iter() {
                if !DECISION_FIELDS.contains(&name) {
                    errors.push(BriefError::at(
                        &format!("{path}.{name}"),
                        BriefErrorKind::UnknownField,
                    ));
                }
            }
            let mut field = |name: &str| match object.get(name) {
                Some(Value::String(text)) => text.clone(),
                other => {
                    let kind = if other.is_some() {
                        BriefErrorKind::WrongType
                    } else {
                        BriefErrorKind::MissingField
                    };
                    errors.push(BriefError::at(&format!("{path}.{name}"), kind));
                    String::new()
                }
            };
            let decision = Decision {
                scope_ref: field("scope_ref"),
                choice: field("choice"),
                reason: field("reason"),
            };
            brief.decisions.push(decision);
        }
    }
    for name in LIST_FIELDS {
        let Some(items) = read_list(name, get(name), in_record, errors) else {
            continue;
        };
        let mut texts = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            match item {
                Value::String(text) => texts.push(text.clone()),
                _ => errors.push(BriefError::at(
                    &format!("{name}[{index}]"),
                    BriefErrorKind::WrongType,
                )),
            }
        }
        match name {
            "preserves" => brief.preserves = texts,
            "assumptions" => brief.assumptions = texts,
            _ => brief.deferred = texts,
        }
    }
    brief
}

fn read_list<'a>(
    name: &str,
    value: Option<&'a Value>,
    in_record: bool,
    errors: &mut Vec<BriefError>,
) -> Option<&'a Vec<Value>> {
    match value {
        None => None,
        Some(Value::Array(items)) if in_record && items.is_empty() => {
            errors.push(BriefError::at(name, BriefErrorKind::Empty));
            None
        }
        Some(Value::Array(items)) => Some(items),
        Some(_) => {
            errors.push(BriefError::at(name, BriefErrorKind::WrongType));
            None
        }
    }
}
