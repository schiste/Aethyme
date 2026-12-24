//! Fixed shared identifiers in gate commands.

use super::*;

/// A fixed value assigned to a name that identifies a shared resource
/// (`COMPOSE_PROJECT_NAME=app`, `DATABASE_URL=...`).
pub(super) fn fixed_shared_name(command: &str) -> bool {
    let bytes = command.as_bytes();
    (0..bytes.len()).any(|index| {
        (index == 0 || !is_name_byte(bytes[index - 1]))
            && screaming_snake_identifier(&command[index..]).is_some_and(|(identifier, end)| {
                command[index + end..].starts_with('=')
                    && SHARED_IDENTIFIER_NAMES.contains(&identifier)
            })
    })
}

/// Environment identifiers that name a shared resource under concurrency.
///
/// A fixed value here is the same defect as a fixed port: two worktrees resolve
/// the same database, container project, or network and overwrite each other.
/// Matched by shape (`COMPOSE_PROJECT_NAME=`) rather than by enumerating every
/// value, so a spelling that is not listed still reads as the shape it is.
const SHARED_IDENTIFIER_NAMES: &[&str] = &[
    "COMPOSE_PROJECT_NAME",
    "DATABASE_URL",
    "DATABASE_NAME",
    "POSTGRES_DB",
    "POSTGRES_USER",
    "POSTGRES_PASSWORD",
    "PGDATABASE",
    "PGUSER",
    "PGPASSWORD",
    "MYSQL_DATABASE",
    "REDIS_URL",
    "MONGODB_URI",
];

/// Prefixes the broker exports to a gate. Their presence means the repository
/// already resolved this value through a lease, so a literal in the same
/// command is describing something else — the image, the far end of a tunnel,
/// or a value asserted in a fixture.
///
/// Lowercase; compared against a lowercased command.
pub(super) const BROKER_VALUE_PREFIXES: &[&str] = &[
    "aethyme_resource_",
    "aethyme_test_db_suffix",
    "aethyme_gate_worker_id",
    "aethyme_gate_cache_dir",
    "aethyme_prepare_cache_dir",
];

pub(super) fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Whether `offset` sits inside a single- or double-quoted run.
///
/// Both quote characters are honoured rather than only the one this repository
/// happens to use, because a gate command is a repository's own text. An
/// unterminated quote runs to the end, which is the conservative reading: it
/// suppresses a finding rather than inventing one.
pub(super) fn inside_quotes(prefix: &str) -> bool {
    let bytes = prefix.as_bytes();
    let mut single = false;
    let mut double = false;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            // A backslash escapes the next byte, so `\'` does not close a run.
            b'\\' => index += 1,
            b'\'' if !double => single = !single,
            b'"' if !single => double = !double,
            _ => {}
        }
        index += 1;
    }
    single || double
}

/// Read a leading SCREAMING_SNAKE identifier, if the text starts with one.
fn screaming_snake_identifier(text: &str) -> Option<(&str, usize)> {
    let end = text
        .find(|character: char| !(character.is_ascii_uppercase() || character == '_'))
        .unwrap_or(text.len());
    // A single letter is a flag or a variable, not a configuration key.
    if end < 3 || !text[..end].contains('_') {
        return None;
    }
    Some((&text[..end], end))
}
