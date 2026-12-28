//! The actions that start from a request file.

use super::*;

pub(super) fn resources_request(parsed: &Parsed, action: &str) -> Result<(), UsageError> {
    let path = parsed.positional.get(1).map(PathBuf::from).ok_or_else(|| {
        UsageError::Message(format!("resources {action} requires <request.json>"))
    })?;
    let request: crate::HostResourceRequest = read_resource_json(&path)?;
    match action {
        "plan" => plan_request(parsed, &request)?,
        "explain" => explain_request(parsed, &request)?,
        _ => acquire_request(parsed, &request)?,
    }
    Ok(())
}
