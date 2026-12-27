//! Sending session and automation notes.

use super::*;

impl Broker {
    pub fn send_session_note(
        &mut self,
        sender_session_id: i64,
        recipient_session_id: i64,
        message: &str,
    ) -> Result<SessionNote, BrokerOpError> {
        if sender_session_id == recipient_session_id {
            return Err(BrokerOpError::InvalidSessionNote {
                reason: "sender and recipient must be different live sessions".into(),
            });
        }
        let message = validated_note_message(message)?;
        for (role, id) in [
            ("sender", sender_session_id),
            ("recipient", recipient_session_id),
        ] {
            let session = self.store.session(id)?;
            if session.status.is_closed() {
                return Err(BrokerOpError::InvalidSessionNote {
                    reason: format!("{role} session {id} is closed"),
                });
            }
        }
        Ok(self
            .store
            .record_session_note(sender_session_id, recipient_session_id, message)?)
    }

    /// Send a note from an automation, which has no session (#1238), to a
    /// session that is not closed. With a fingerprint, a repeat while the
    /// previous note is still unread returns that note instead of queueing
    /// another, so a recurring check never floods its recipient.
    pub fn send_automation_note(
        &mut self,
        sender: &str,
        recipient_session_id: i64,
        message: &str,
        fingerprint: Option<&str>,
    ) -> Result<crate::types::AutomationNoteSend, BrokerOpError> {
        validate_automation_sender(sender)?;
        let message = validated_note_message(message)?;
        if let Some(fingerprint) = fingerprint
            && (fingerprint.is_empty()
                || fingerprint.len() > AUTOMATION_NOTE_FINGERPRINT_MAX_BYTES
                || fingerprint
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control()))
        {
            return Err(BrokerOpError::InvalidSessionNote {
                reason: format!(
                    "fingerprint must be 1-{AUTOMATION_NOTE_FINGERPRINT_MAX_BYTES} bytes without whitespace"
                ),
            });
        }
        let recipient = self.store.session(recipient_session_id)?;
        if recipient.status.is_closed() {
            return Err(BrokerOpError::InvalidSessionNote {
                reason: format!("recipient session {recipient_session_id} is closed"),
            });
        }
        let (note, deduplicated) = self.store.record_automation_note(
            sender,
            recipient_session_id,
            message,
            fingerprint,
        )?;
        Ok(crate::types::AutomationNoteSend { note, deduplicated })
    }
}

/// A note body is one trimmed line of plain text within the size bound,
/// whoever sends it.
fn validated_note_message(message: &str) -> Result<&str, BrokerOpError> {
    let message = message.trim();
    if message.is_empty() {
        return Err(BrokerOpError::InvalidSessionNote {
            reason: "message must not be empty".into(),
        });
    }
    if message.len() > SESSION_NOTE_MAX_BYTES {
        return Err(BrokerOpError::InvalidSessionNote {
            reason: format!(
                "message is {} bytes; maximum is {SESSION_NOTE_MAX_BYTES}",
                message.len()
            ),
        });
    }
    if message.chars().any(char::is_control) {
        return Err(BrokerOpError::InvalidSessionNote {
            reason: "message must be one line of plain text without control characters".into(),
        });
    }
    Ok(message)
}

/// `automation:<name>`, the name 1-64 lowercase ASCII letters, digits, `.`,
/// `_` or `-`, starting with a letter or digit.
fn validate_automation_sender(sender: &str) -> Result<(), BrokerOpError> {
    let valid = sender
        .strip_prefix(AUTOMATION_SENDER_PREFIX)
        .is_some_and(|name| {
            (1..=64).contains(&name.len())
                && name
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                && name.chars().all(|c| {
                    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-')
                })
        });
    if valid {
        Ok(())
    } else {
        Err(BrokerOpError::InvalidSessionNote {
            reason: format!(
                "sender {sender:?} must be automation:<name>, the name 1-64 lowercase letters, digits, '.', '_' or '-'"
            ),
        })
    }
}
