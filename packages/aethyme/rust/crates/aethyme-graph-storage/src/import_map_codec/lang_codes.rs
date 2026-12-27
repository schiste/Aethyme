//! The stable on-disk codes of languages.

use crate::main_graph::Lang;

impl Lang {
    pub(super) fn code(self) -> u8 {
        match self {
            Lang::TypeScript => 0,
            Lang::JavaScript => 1,
            Lang::Python => 2,
            Lang::Markdown => 3,
            Lang::Unparsed => 4,
            Lang::Rust => 5,
            Lang::Php => 6,
        }
    }

    pub(super) fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Lang::TypeScript,
            1 => Lang::JavaScript,
            2 => Lang::Python,
            3 => Lang::Markdown,
            4 => Lang::Unparsed,
            5 => Lang::Rust,
            6 => Lang::Php,
            _ => return None,
        })
    }
}
