//! The stable on-disk codes of edge kinds and file classes.

use crate::main_graph::{EdgeKind, FileClass};

impl EdgeKind {
    /// The stable on-disk code. Exhaustive on purpose: a new kind must be
    /// given a code here, never silently renumbered.
    pub(super) fn code(self) -> u8 {
        match self {
            EdgeKind::Import => 0,
            EdgeKind::TypeImport => 1,
            EdgeKind::Dynamic => 2,
            EdgeKind::Mock => 3,
            EdgeKind::Reexport => 4,
            EdgeKind::DocLink => 5,
            EdgeKind::PyLocal => 6,
            EdgeKind::DataRef => 7,
        }
    }

    pub(super) fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => EdgeKind::Import,
            1 => EdgeKind::TypeImport,
            2 => EdgeKind::Dynamic,
            3 => EdgeKind::Mock,
            4 => EdgeKind::Reexport,
            5 => EdgeKind::DocLink,
            6 => EdgeKind::PyLocal,
            7 => EdgeKind::DataRef,
            _ => return None,
        })
    }
}

impl FileClass {
    pub(super) fn code(self) -> u8 {
        match self {
            FileClass::Source => 0,
            FileClass::Test => 1,
            FileClass::Doc => 2,
            FileClass::Config => 3,
            FileClass::Other => 4,
        }
    }

    pub(super) fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => FileClass::Source,
            1 => FileClass::Test,
            2 => FileClass::Doc,
            3 => FileClass::Config,
            4 => FileClass::Other,
            _ => return None,
        })
    }
}
