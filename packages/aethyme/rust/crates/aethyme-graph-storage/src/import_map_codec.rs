//! The on-disk layout of an [`ImportMap`] (`imports.bin`).
//!
//! The layout is columnar so that opening a map is a handful of bulk reads
//! with no per-edge parsing: every column is a fixed-width array, every string
//! lives once in an interned pool, and references and edges are stored as
//! cumulative end offsets (CSR), so one file's references or one reference's
//! targets are a slice, not a decode.
//!
//! ```text
//! magic "AIM3" | schema u32
//! files u32 | refs u32 | names u32 | targets u32 | strings u32 | configs u32
//! fingerprint: len u32, bytes
//! strings:  end u32 x strings, then the UTF-8 bytes of all of them
//!           (the first `files` strings are the file paths, in order)
//! files:    class u8 x files | lang u8 x files | oid [u8; 20] x files
//!           | refs_end u32 x files
//! refs:     kind u8 x refs | spec u32 x refs | names_end u32 x refs
//!           | targets_end u32 x refs
//! names:    string index u32 x names
//! targets:  file index u32 x targets
//! configs:  path string index u32 x configs | blob_end u32 x configs | bytes
//! ```
//!
//! All integers are little-endian. Decoding validates every offset, index and
//! code, so a truncated or corrupted file is an error, never a panic or a
//! misread; a map written under another schema is refused by its header.

use std::collections::HashMap;

use crate::main_graph::MainGraphError;

mod columns;
mod decode;
mod encode;
mod kind_codes;
mod lang_codes;
mod pool;
mod reader;
pub(crate) use decode::decode;
pub(crate) use encode::encode;

#[cfg(test)]
mod tests;

const MAGIC: [u8; 4] = *b"AIM3";

fn bad(message: impl Into<String>) -> MainGraphError {
    MainGraphError::Format(message.into())
}

/// Interns strings into one pool, in first-seen order.
#[derive(Default)]
struct Pool<'a> {
    index: HashMap<&'a str, u32>,
    order: Vec<&'a str>,
}

/// A bounds-checked reader over the file's bytes.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

#[derive(Clone, Copy)]
struct Column<'a>(&'a [u8]);

/// The string pool: one text, cut at recorded ends.
struct Strings<'t> {
    text: &'t str,
    ends: Column<'t>,
    count: usize,
}
