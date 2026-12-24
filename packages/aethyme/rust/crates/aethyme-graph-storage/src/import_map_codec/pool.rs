//! Writing primitives: checked widths and the interned string pool.

use super::{Pool, bad};
use crate::main_graph::MainGraphError;

pub(super) fn to_u32(value: usize, what: &str) -> Result<u32, MainGraphError> {
    u32::try_from(value).map_err(|_| bad(format!("import map has too many {what}")))
}

pub(super) fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

impl<'a> Pool<'a> {
    pub(super) fn intern(&mut self, text: &'a str) -> Result<u32, MainGraphError> {
        if let Some(found) = self.index.get(text) {
            return Ok(*found);
        }
        let id = to_u32(self.order.len(), "strings")?;
        self.index.insert(text, id);
        self.order.push(text);
        Ok(id)
    }
}
