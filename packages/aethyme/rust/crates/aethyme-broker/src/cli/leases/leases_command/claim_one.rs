//! A single claim, with its warnings and repository knowledge.

use super::*;

pub(super) fn claim_one(
    parsed: &Parsed,
    broker: &mut crate::Broker,
    session: i64,
    session_info: &crate::Session,
    path: &str,
) -> Result<(), UsageError> {
    let is_directory = std::path::Path::new(&session_info.worktree_path)
        .join(path)
        .is_dir();
    let scope_warning = crate::leases::exact_directory_claim_warning(path, is_directory);
    let report = broker.claim_lease(session, path, parsed.ttl_seconds.map(|s| s * 1000))?;
    let knowledge = crate::agent_hook::knowledge::touch::claim(
        broker,
        session,
        std::slice::from_ref(&report.path),
    );
    if parsed.json {
        print_claim_json(&report, scope_warning, knowledge)?;
    } else {
        print_claim_text(&report, session, path, scope_warning, knowledge);
    }
    Ok(())
}

fn print_claim_json(
    report: &crate::LeaseClaimReport,
    scope_warning: Option<String>,
    knowledge: Option<String>,
) -> Result<(), UsageError> {
    let mut value = serde_json::to_value(report)?;
    let object = value
        .as_object_mut()
        .expect("lease claim report is an object");
    object.insert(
        "scope".into(),
        serde_json::to_value(if report.path.ends_with('/') {
            crate::types::LeaseScope::RecursiveDirectory
        } else {
            crate::types::LeaseScope::Exact
        })?,
    );
    if let Some(warning) = scope_warning {
        object.insert("warning".into(), serde_json::Value::String(warning));
    }
    if let Some(text) = knowledge {
        object.insert(
            "knowledge_context".into(),
            serde_json::json!({"untrusted": true, "text": text}),
        );
    }
    out!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

fn print_claim_text(
    report: &crate::LeaseClaimReport,
    session: i64,
    path: &str,
    scope_warning: Option<String>,
    knowledge: Option<String>,
) {
    out!(
        "Session {session} claimed {path} as a {} lease.",
        if report.path.ends_with('/') {
            "recursive directory"
        } else {
            "exact"
        }
    );
    if let Some(warning) = scope_warning {
        out!("  warning: {warning}");
    }
    for warning in &report.warnings {
        out!(
            "  note: {}",
            crate::lease_wording::path_overlap(
                &format!(
                    "session {} ({}) [{}]",
                    warning.session_id,
                    warning
                        .holder_context
                        .as_deref()
                        .or(warning.holder_status.as_deref())
                        .unwrap_or("unknown"),
                    warning.kind.as_str()
                ),
                &warning.path,
                warning.reason.as_deref()
            )
        );
        if let Some(changes) = &warning.other_changes {
            out!("{}", crate::overlap_diff::render(changes, "    "));
        }
    }
    if let Some(text) = knowledge {
        out!("{text}");
    }
}
