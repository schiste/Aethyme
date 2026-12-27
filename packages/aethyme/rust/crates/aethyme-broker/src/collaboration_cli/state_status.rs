//! What `status` says about the stored state.

use super::*;

/// The state root and, when it exists, the store read through a read-only
/// snapshot. Every problem is reported under `state.refusal`.
pub(super) fn state_status(
    main_root: &Path,
    project: &ProjectKey,
    value: &mut Value,
    text: &mut String,
    next: &mut Vec<String>,
) {
    let refusal = |value: &mut Value,
                   text: &mut String,
                   next: &mut Vec<String>,
                   code: &str,
                   message: String| {
        value["state"]["refusal"] = json!({
            "code": code,
            "message": message,
            "next_action": next_action_for(code),
        });
        text.push_str(&format!("  state: refused ({code}): {message}\n"));
        if let Some(action) = next_action_for(code) {
            next.push(action.into());
        }
    };
    let (root, project_dir, exists) = match locate_for_repository(main_root, project) {
        Ok(located) => located,
        Err(error) => {
            value["state"] = json!({});
            refusal(value, text, next, error.code(), error.to_string());
            return;
        }
    };
    value["state"] = json!({
        "root": root.path(),
        "root_source": root.source(),
        "project_dir": project_dir,
        "initialized": exists,
    });
    text.push_str(&format!(
        "  state root: {} ({})\n",
        root.path().display(),
        serde_json::to_value(root.source())
            .ok()
            .and_then(|source| source
                .get("setting")
                .and_then(Value::as_str)
                .map(str::to_string))
            .unwrap_or_else(|| "explicit".into())
    ));
    if !exists {
        text.push_str("  state: not created yet (the first captured submit creates it)\n");
        return;
    }
    let snapshot = match inspect_for_repository(main_root, project) {
        Ok(Some(snapshot)) => snapshot,
        Ok(None) => {
            value["state"]["initialized"] = json!(false);
            return;
        }
        Err(error) => {
            refusal(value, text, next, error.code(), error.to_string());
            return;
        }
    };
    let profile = &snapshot.durability;
    value["state"]["durability"] = serde_json::to_value(profile).unwrap_or(Value::Null);
    value["state"]["receipt_label"] = json!(profile.receipt_label());
    value["state"]["schema_version"] = json!(snapshot.schema_version);
    value["state"]["min_compatible_schema"] = json!(snapshot.min_compatible_schema);
    value["state"]["needs_migration"] = json!(snapshot.needs_migration);
    text.push_str(&format!(
        "  durability: {} ({}{}), schema {} (readable from {}){}\n",
        profile.receipt_label(),
        profile.filesystem,
        profile
            .limitation
            .as_deref()
            .map(|why| format!("; {why}"))
            .unwrap_or_default(),
        snapshot.schema_version,
        snapshot.min_compatible_schema,
        if snapshot.needs_migration {
            "; the next writable open migrates it"
        } else {
            ""
        }
    ));
    match capture_summary(&snapshot) {
        Ok((captures, unfinished_gc)) => {
            let attention = captures["attention"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let by_state = captures["by_state"]
                .as_object()
                .cloned()
                .unwrap_or_default();
            text.push_str(&format!(
                "  captures: {}; {} bytes reserved\n",
                if by_state.is_empty() {
                    "none".to_string()
                } else {
                    by_state
                        .iter()
                        .map(|(state, count)| format!("{count} {state}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                },
                captures["reserved_bytes"]
            ));
            for operation in &attention {
                text.push_str(&format!(
                    "    {} {}{}\n",
                    operation["operation_id"].as_str().unwrap_or("?"),
                    operation["state"].as_str().unwrap_or("?"),
                    operation["code"]
                        .as_str()
                        .map(|code| format!(" ({code})"))
                        .unwrap_or_default()
                ));
            }
            if attention.iter().any(|operation| {
                matches!(
                    operation["state"].as_str(),
                    Some("intent" | "copying" | "sealed")
                )
            }) {
                next.push(
                    "`aethyme collab capture recover` resolves captures a crashed process left \
                     in flight (live ones are skipped)"
                        .into(),
                );
            }
            if unfinished_gc > 0 {
                text.push_str(&format!(
                    "  reclamation: {unfinished_gc} unfinished apply\n"
                ));
                next.push("`aethyme collab gc resume` finishes the interrupted apply".into());
            }
            value["captures"] = captures;
            value["gc"] = json!({ "unfinished_generations": unfinished_gc });
        }
        Err(error) => refusal(value, text, next, "sqlite", error.to_string()),
    }
}

/// Captures by state, reservations and captures needing attention, and the
/// number of unfinished reclamation generations, from a read-only snapshot.
/// Tables an older store lacks read as empty.
fn capture_summary(
    snapshot: &crate::collaboration_state::CollaborationSnapshot,
) -> rusqlite::Result<(Value, i64)> {
    let connection = snapshot.connection();
    let mut by_state = serde_json::Map::new();
    let mut reserved = 0_i64;
    let mut attention = Vec::new();
    if snapshot.has_table("capture_operations") {
        let mut statement = connection.prepare(
            "SELECT state, count(*) FROM capture_operations GROUP BY state ORDER BY state",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (state, count) = row?;
            by_state.insert(state, json!(count));
        }
        reserved = connection.query_row(
            "SELECT COALESCE(SUM(reserved_bytes), 0) FROM capture_operations
             WHERE state IN ('intent', 'copying', 'sealed')",
            [],
            |row| row.get(0),
        )?;
        attention = operations(
            connection,
            "WHERE state IN ('intent', 'copying', 'sealed', 'failed', 'incomplete')",
        )?;
    }
    let unfinished_gc = if snapshot.has_table("gc_generations") {
        connection.query_row(
            "SELECT count(*) FROM gc_generations WHERE state != 'done'",
            [],
            |row| row.get(0),
        )?
    } else {
        0
    };
    Ok((
        json!({
            "by_state": by_state,
            "reserved_bytes": reserved,
            "attention": attention,
        }),
        unfinished_gc,
    ))
}

/// Up to 50 capture operations matching `filter`, most recent first.
fn operations(connection: &rusqlite::Connection, filter: &str) -> rusqlite::Result<Vec<Value>> {
    let mut statement = connection.prepare(&format!(
        "SELECT operation_id, state, outcome_code, updated_ms FROM capture_operations {filter}
         ORDER BY updated_ms DESC, operation_id LIMIT 50"
    ))?;
    let rows = statement.query_map([], |row| {
        Ok(json!({
            "operation_id": row.get::<_, String>(0)?,
            "state": row.get::<_, String>(1)?,
            "code": row.get::<_, Option<String>>(2)?,
            "updated_ms": row.get::<_, i64>(3)?,
        }))
    })?;
    rows.collect()
}
