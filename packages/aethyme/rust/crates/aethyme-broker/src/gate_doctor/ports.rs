//! Hardcoded ports in gate commands.

use super::*;

/// A hardcoded listening port in a gate command.
///
/// Parsed rather than substring-matched. The previous check looked for the
/// literal `:5432` and `=5432`, which both miss the two most common dev-server
/// ports (`:3000`, `:8080`) entirely and fire on unrelated text — a fixture
/// string, or `:15432` standing in for a non-default port.
///
/// Three shapes are recognised, all of which name one specific port:
///
/// - `:NNNN` as a URL authority or host separator (`http://localhost:3000`)
/// - `PORT=NNNN` and `--port NNNN` / `--port=NNNN`
/// - a bare `-p NNNN` is *not* matched: `-p` is too overloaded (it is
///   `cargo --package`, `docker publish`, `pgrep`) to carry this meaning
///
/// A non-default port is as much a collision as the default one, so the whole
/// digit run is read: `:15432` is port 15432, never `5432` with a stray prefix.
pub(super) fn hardcoded_port(command: &str) -> Option<u16> {
    let bytes = command.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        // `:NNNN` after a host — the `localhost:3000` case is the reason this is
        // a parse and not a token list.
        if bytes[index] == b':'
            && bytes.get(index + 1).is_some_and(u8::is_ascii_digit)
            && host_before_colon(&command[..index])
            // A quoted literal names a value under test, not a listener:
            // `grep -c ':5432' expected.txt` asserts about a port without
            // binding one. Only a colon outside quotes configures anything.
            && !inside_quotes(&command[..index])
            && let Some((port, _)) = port_digits(&command[index + 1..])
        {
            return Some(port);
        }
        // `PORT=NNNN`, `PGPORT=NNNN`, `SERVER_PORT=NNNN`: an identifier that
        // names a port, assigned a number.
        if (index == 0 || !is_name_byte(bytes[index - 1]))
            && let Some(port) = port_assignment(&command[index..])
        {
            return Some(port);
        }
        // `--port NNNN` / `--port=NNNN`.
        let rest = &command[index..];
        if let Some(tail) = rest
            .strip_prefix("--port=")
            .or_else(|| rest.strip_prefix("--port "))
            && let Some((port, _)) = port_digits(tail)
        {
            return Some(port);
        }
        index += 1;
    }
    None
}

/// Whether the text before a `:NNNN` names a host, so the digits are a port.
///
/// A host is `localhost`, an IP address, a dotted name, a bare `:3000` listen
/// address, a URL authority (`postgres://db:5432`), or the published half of a
/// Docker mapping (`5432:5432`). Anything else is a name with a tag —
/// `postgres:16`, `node:20-alpine`, `ghcr.io/acme/app:1234` — which pins a
/// version, not a listener. A dotted registry path counts as an image, not a
/// host, because the segment that carries the tag follows a `/`.
fn host_before_colon(prefix: &str) -> bool {
    let start = prefix
        .rfind(|character: char| {
            character.is_ascii_whitespace()
                || matches!(character, '/' | '@' | '=' | '\'' | '"' | '(')
        })
        .map_or(0, |position| position + 1);
    let segment = &prefix[start..];
    let delimiter = prefix[..start].chars().last();
    let authority = prefix[..start].ends_with("//") || delimiter == Some('@');
    if delimiter == Some('/') && !authority {
        // `registry/name:tag` — an image path, never a host.
        return false;
    }
    segment.is_empty()
        || authority
        || segment.eq_ignore_ascii_case("localhost")
        || segment
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
        || (segment.contains('.') && !segment.contains('/'))
}

/// `NAME=NNNN` where `NAME` is `PORT`, ends in `_PORT`, or is `PGPORT`, in any
/// case. A word that merely ends in those letters (`SUPPORT`, `REPORT`) is not
/// a port variable.
fn port_assignment(text: &str) -> Option<u16> {
    let end =
        text.find(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))?;
    let name = &text[..end];
    let value = text[end..].strip_prefix('=')?;
    let upper = name.to_ascii_uppercase();
    if upper == "PORT" || upper == "PGPORT" || upper.ends_with("_PORT") {
        return port_digits(value).map(|(port, _)| port);
    }
    None
}
