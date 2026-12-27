//! MCP stdio framing: one JSON-RPC message per line.
//!
//! The hub reads whole messages to rewrite ids; it never logs them.

use serde_json::{Value, json};
use std::io::{self, BufRead};

mod message;

pub use message::{Kind, RETRYABLE, error_response, kind, retryable_error};

/// Messages longer than this close the connection that sent them.
pub const MAX_MESSAGE_BYTES: usize = 32 * 1024 * 1024;

/// One newline-terminated message without its newline; `None` at end of
/// stream. A final unterminated message is returned as is.
pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let available = match reader.fill_buf() {
            Ok(available) => available,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            return Ok((!line.is_empty()).then_some(line));
        }
        if let Some(position) = available.iter().position(|byte| *byte == b'\n') {
            line.extend_from_slice(&available[..position]);
            reader.consume(position + 1);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return Ok(Some(line));
        }
        let length = available.len();
        line.extend_from_slice(available);
        reader.consume(length);
        if line.len() > MAX_MESSAGE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "an MCP message exceeds 32 MiB",
            ));
        }
    }
}

/// How many non-JSON lines a connect-time read skips before giving up.
const MAX_NOISE_LINES: usize = 64;

/// The next line that is a JSON object, skipping lines that are not (a
/// server's stray banner or warning on stdout). `None` at end of stream or
/// after [`MAX_NOISE_LINES`] skipped lines.
pub fn read_json_message(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    for _ in 0..=MAX_NOISE_LINES {
        let Some(line) = read_message(reader)? else {
            return Ok(None);
        };
        if serde_json::from_slice::<Value>(&line).is_ok_and(|value| value.is_object()) {
            return Ok(Some(line));
        }
    }
    Ok(None)
}

/// The message as one line, newline included.
pub fn encode(value: &Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(value).unwrap_or_default();
    bytes.push(b'\n');
    bytes
}
