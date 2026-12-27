//! A bounds-checked cursor over the bytes of a map.

use super::{Column, Reader, bad};
use crate::main_graph::MainGraphError;

impl<'a> Reader<'a> {
    pub(super) fn take(&mut self, length: usize) -> Result<&'a [u8], MainGraphError> {
        let end = self
            .at
            .checked_add(length)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| bad("import map is truncated"))?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    pub(super) fn u32(&mut self) -> Result<u32, MainGraphError> {
        let raw = self.take(4)?;
        Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }

    /// A column of `count` u32s, checked against the bytes that remain before
    /// anything is allocated for it.
    pub(super) fn column(&mut self, count: usize) -> Result<Column<'a>, MainGraphError> {
        let length = count
            .checked_mul(4)
            .ok_or_else(|| bad("import map column is too long"))?;
        Ok(Column(self.take(length)?))
    }
}
