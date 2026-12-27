//! A JSON reader that keeps byte spans, for editing a file in place.
//!
//! [`super::repair`] rewrites one server entry of an agent's JSON
//! configuration and must leave every other byte (key order, indentation,
//! spacing, unknown keys, other entries) exactly as it was. Re-serialising a
//! parsed value cannot promise that, so this reader records where each value
//! starts and ends, and the caller replaces only those ranges.
//!
//! It accepts exactly RFC 8259 JSON (no comments, no trailing commas) and
//! decodes strings, including `\u` escapes and surrogate pairs.

mod containers;
mod edit;
mod indent;
mod node;
mod scan;
mod string;
mod value;

pub use edit::{apply, quote};
pub use indent::{indent_unit, line_indent, render_string_array};

/// A parsed value and its byte range `start..end` in the source.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Object(Vec<Member>),
    Array(Vec<Node>),
    String(String),
    /// A number, `true`, `false` or `null`.
    Scalar,
}

/// One object member: the decoded key, where the key starts, and the value.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub key: String,
    pub key_start: usize,
    pub value: Node,
}

const MAX_DEPTH: usize = 256;

/// Parse a whole document. The error names a byte offset, never content.
pub fn parse(text: &str) -> Result<Node, String> {
    let mut parser = Parser {
        bytes: text.as_bytes(),
        text,
        position: 0,
    };
    parser.skip_whitespace();
    let node = parser.value(0)?;
    parser.skip_whitespace();
    if parser.position != parser.bytes.len() {
        return Err(format!("unexpected data at byte {}", parser.position));
    }
    Ok(node)
}

struct Parser<'a> {
    bytes: &'a [u8],
    text: &'a str,
    position: usize,
}

/// One replacement of `start..end` by `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub text: String,
}
