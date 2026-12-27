//! `broker note`.

use super::*;

/// The refusals of `broker note` that read only the parsed arguments, in the
/// order and with the messages its handler gives. They run before the broker
/// opens, whose startup maintenance a refused command must not trigger.
fn validate_note_arguments(parsed: &Parsed) -> Result<(), UsageError> {
    let require = |present: bool, message: &str| {
        if present {
            Ok(())
        } else {
            Err(UsageError::Message(message.into()))
        }
    };
    let single = parsed.positional.len() == 1;
    match parsed.positional.first().map(String::as_str) {
        Some("send") if single && parsed.note_from.is_some() => {
            if parsed.session.is_some() {
                return Err(UsageError::Message(
                    "note send takes --session <sender> or --from automation:<name>, not both"
                        .into(),
                ));
            }
            require(
                parsed.to_session.is_some(),
                "note send requires --to-session <recipient>",
            )?;
            require(
                parsed.message.is_some(),
                "note send requires --message <text>",
            )
        }
        Some("send") if single => {
            if parsed.fingerprint.is_some() {
                return Err(UsageError::Message(
                    "--fingerprint applies only to note send --from automation:<name>".into(),
                ));
            }
            require(
                parsed.session.is_some(),
                "note send requires --session <sender>",
            )?;
            require(
                parsed.to_session.is_some(),
                "note send requires --to-session <recipient>",
            )?;
            require(
                parsed.message.is_some(),
                "note send requires --message <text>",
            )
        }
        Some("list") if single => require(
            parsed.session.is_some(),
            "note list requires --session <recipient>",
        ),
        Some("ack") if single => {
            require(
                parsed.session.is_some(),
                "note ack requires --session <recipient>",
            )?;
            if parsed.automation_note_id.is_some() {
                if parsed.note_id.is_some() {
                    return Err(UsageError::Message(
                        "note ack takes --id or --automation-id, not both".into(),
                    ));
                }
                return Ok(());
            }
            require(
                parsed.note_id.is_some(),
                "note ack requires --id <note-id> or --automation-id <note-id>",
            )
        }
        Some(other) => Err(UsageError::Message(format!(
            "unknown note action {other:?} — expected send, list, or ack"
        ))),
        None => Err(UsageError::Message(
            "note requires an action: send, list, or ack".into(),
        )),
    }
}

/// `broker note`.
pub(in super::super) fn run_note(parsed: Parsed) -> Result<(), UsageError> {
    validate_note_arguments(&parsed)?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    match parsed.positional.first().map(String::as_str) {
        Some("send") if parsed.positional.len() == 1 && parsed.note_from.is_some() => {
            if parsed.session.is_some() {
                return Err(UsageError::Message(
                    "note send takes --session <sender> or --from automation:<name>, not both"
                        .into(),
                ));
            }
            let sender = parsed.note_from.as_deref().unwrap_or_default();
            let recipient = parsed.to_session.ok_or_else(|| {
                UsageError::Message("note send requires --to-session <recipient>".into())
            })?;
            let message = parsed
                .message
                .as_deref()
                .ok_or_else(|| UsageError::Message("note send requires --message <text>".into()))?;
            let sent = broker.send_automation_note(
                sender,
                recipient,
                message,
                parsed.fingerprint.as_deref(),
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&sent)?);
            } else if sent.deduplicated {
                out!(
                    "Automation note {} from {} to session {} is still unread; not sent again.",
                    sent.note.id,
                    sent.note.sender,
                    sent.note.recipient_session_id
                );
            } else {
                out!(
                    "Sent automation note {} from {} to session {}.",
                    sent.note.id,
                    sent.note.sender,
                    sent.note.recipient_session_id
                );
            }
        }
        Some("send") if parsed.positional.len() == 1 => {
            if parsed.fingerprint.is_some() {
                return Err(UsageError::Message(
                    "--fingerprint applies only to note send --from automation:<name>".into(),
                ));
            }
            let sender = parsed.session.ok_or_else(|| {
                UsageError::Message("note send requires --session <sender>".into())
            })?;
            let recipient = parsed.to_session.ok_or_else(|| {
                UsageError::Message("note send requires --to-session <recipient>".into())
            })?;
            let message = parsed
                .message
                .as_deref()
                .ok_or_else(|| UsageError::Message("note send requires --message <text>".into()))?;
            let note = broker.send_session_note(sender, recipient, message)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&note)?);
            } else {
                out!(
                    "Sent broker note {} from session {} to session {}.",
                    note.id,
                    note.sender_session_id,
                    note.recipient_session_id
                );
            }
        }
        Some("list") if parsed.positional.len() == 1 => {
            let recipient = parsed.session.ok_or_else(|| {
                UsageError::Message("note list requires --session <recipient>".into())
            })?;
            let list = broker.session_note_list(recipient)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&list)?);
            } else if list.notes.is_empty() && list.automation_notes.is_empty() {
                out!("No broker notes for session {recipient}.");
            } else {
                let state = |acknowledged: Option<i64>| {
                    if acknowledged.is_some() {
                        "acknowledged"
                    } else {
                        "unread"
                    }
                };
                out!("{:<6} {:<24} {:<14} MESSAGE", "ID", "FROM", "STATE");
                for note in &list.notes {
                    out!(
                        "{:<6} {:<24} {:<14} {}",
                        note.id,
                        format!("session {}", note.sender_session_id),
                        state(note.acknowledged_at),
                        note.message
                    );
                }
                for note in &list.automation_notes {
                    out!(
                        "{:<6} {:<24} {:<14} {}",
                        format!("a{}", note.id),
                        note.sender,
                        state(note.acknowledged_at),
                        note.message
                    );
                }
                out!("Unread: {}", list.unread_count);
                if !list.automation_notes.is_empty() {
                    out!("Acknowledge an aN row with --automation-id N.");
                }
            }
        }
        Some("ack") if parsed.positional.len() == 1 => {
            let recipient = parsed.session.ok_or_else(|| {
                UsageError::Message("note ack requires --session <recipient>".into())
            })?;
            if let Some(note_id) = parsed.automation_note_id {
                if parsed.note_id.is_some() {
                    return Err(UsageError::Message(
                        "note ack takes --id or --automation-id, not both".into(),
                    ));
                }
                let note = broker.acknowledge_automation_note(recipient, note_id)?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&note)?);
                } else {
                    out!("Acknowledged automation note {}.", note.id);
                }
                return Ok(());
            }
            let note_id = parsed.note_id.ok_or_else(|| {
                UsageError::Message(
                    "note ack requires --id <note-id> or --automation-id <note-id>".into(),
                )
            })?;
            let note = broker.acknowledge_session_note(recipient, note_id)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&note)?);
            } else {
                out!("Acknowledged broker note {}.", note.id);
            }
        }
        Some(other) => {
            return Err(UsageError::Message(format!(
                "unknown note action {other:?} — expected send, list, or ack"
            )));
        }
        None => {
            return Err(UsageError::Message(
                "note requires an action: send, list, or ack".into(),
            ));
        }
    }
    Ok(())
}
