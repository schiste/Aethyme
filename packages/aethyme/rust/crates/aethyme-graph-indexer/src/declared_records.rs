//! Turn one parsed `decides:` or `deprecates:` section into a record.

use aethyme_graph_schema::{DecisionStatus, EdgeAttributes};

use crate::declared_decisions::{DeclaredRecord, Fields};

fn field<'a>(fields: &'a Fields, name: &str) -> Option<&'a Vec<String>> {
    fields.iter().find(|(key, _)| key == name).map(|(_, v)| v)
}

fn targets(fields: &Fields) -> Result<Vec<String>, String> {
    let values = field(fields, "targets").ok_or("missing `targets`")?;
    if values.is_empty()
        || values
            .iter()
            .any(|v| v.is_empty() || v.starts_with('\u{0}'))
    {
        return Err("`targets` must be a non-empty list of quoted or plain strings".into());
    }
    Ok(values.clone())
}

pub(crate) fn decides(fields: &Fields) -> Result<DeclaredRecord, String> {
    let status = match field(fields, "status")
        .and_then(|v| v.first())
        .map(String::as_str)
    {
        Some("active") => DecisionStatus::Active,
        Some("superseded") => DecisionStatus::Superseded,
        Some("rejected") => DecisionStatus::Rejected,
        Some(other) => {
            return Err(format!(
                "unknown status `{}`",
                other.trim_start_matches('\u{0}')
            ));
        }
        None => return Err("missing `status`".into()),
    };
    Ok(DeclaredRecord {
        attributes: EdgeAttributes::Decides {
            decision_status: status,
        },
        targets: targets(fields)?,
    })
}

pub(crate) fn deprecates(fields: &Fields) -> Result<DeclaredRecord, String> {
    let since = match field(fields, "since").and_then(|v| v.first()) {
        Some(value) if value.starts_with('\u{0}') => return Err("malformed `since`".into()),
        Some(value) => Some(value.as_str().into()),
        None => None,
    };
    Ok(DeclaredRecord {
        attributes: EdgeAttributes::Deprecates {
            since_version: since,
        },
        targets: targets(fields)?,
    })
}
