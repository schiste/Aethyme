//! Activating and deactivating the service.

use super::*;

#[cfg(target_os = "macos")]
pub(crate) fn control(
    home: &Path,
    uuid: &str,
    action: &str,
    confirmation: Option<&str>,
) -> io::Result<Value> {
    if action == "status"
        && let Ok((repository, marker_uuid)) = current_repository()
        && let Ok(running) = std::env::current_exe()
        && automatic_refresh_proof(home, uuid, &marker_uuid, &repository, &running).is_ok()
    {
        let refreshed = refresh_current(home, uuid);
        // A refresh that stopped part-way leaves no loadable plan: report
        // the refresh itself rather than failing the status call.
        let mut status =
            control_with(home, uuid, "status", None, launchctl).unwrap_or_else(|error| {
                json!({
                    "schema": CONTROL_SCHEMA,
                    "action": "status",
                    "installation_state": "unreadable_after_refresh",
                    "error": bounded_error(&error.to_string()),
                    "next_action": REFRESH_COMMAND,
                    "delivery_proven": false
                })
            });
        if let Some(object) = status.as_object_mut() {
            object.insert(
                "automatic_refresh".into(),
                serde_json::to_value(&refreshed).map_err(io::Error::other)?,
            );
        }
        return Ok(status);
    }
    if action == "status"
        && let Ok((repository, marker_uuid)) = current_repository()
    {
        let retry = retry_unconfirmed_load_with(
            home,
            uuid,
            &marker_uuid,
            &repository,
            crate::scheduled_service::launchd::label_state,
            launchctl,
        )
        .unwrap_or_else(|error| {
            Some(json!({"retried": false, "error": bounded_error(&error.to_string())}))
        });
        if let Some(retry) = retry {
            let mut status = control_with(home, uuid, "status", None, launchctl)?;
            if let Some(object) = status.as_object_mut() {
                object.insert("load_retry".into(), retry);
            }
            return Ok(status);
        }
    }
    if matches!(action, "status" | "uninstall")
        && let Some(result) = control_dead_record(
            home,
            uuid,
            action,
            confirmation,
            crate::scheduled_service::launchd::label_state,
        )?
    {
        return Ok(result);
    }
    control_with(home, uuid, action, confirmation, launchctl)
}
