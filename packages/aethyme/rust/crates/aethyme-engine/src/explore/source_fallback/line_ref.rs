//! Line references in results.

use super::*;

impl<'a> LineRef<'a> {
    pub(super) fn definition(def: &'a Definition, end_line: u32) -> Self {
        Self::Definition {
            line: def.start_line,
            end_line,
            symbol: &def.name,
            symbol_kind: &def.kind,
        }
    }

    pub(super) fn covers(&self, location: u32) -> bool {
        let (start, end) = match *self {
            Self::Definition { line, end_line, .. }
            | Self::Match {
                line,
                end_line: Some(end_line),
            } => (line, end_line),
            Self::DefinitionLine { line }
            | Self::Match {
                line,
                end_line: None,
            } => (line, line),
        };
        (start..=end.max(start)).contains(&location)
    }
}
