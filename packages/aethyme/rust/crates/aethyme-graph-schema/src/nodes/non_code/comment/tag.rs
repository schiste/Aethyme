//! The recognized comment tags.

use serde::{Deserialize, Serialize};

/// Recognized tags for first-class comments. Untagged inline
/// comments are stored as attributes on the enclosing statement,
/// not as nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentTag {
    Todo,
    Fixme,
    Note,
    Decision,
    SeeAlso,
}

impl CommentTag {
    pub const fn name(self) -> &'static str {
        match self {
            CommentTag::Todo => "todo",
            CommentTag::Fixme => "fixme",
            CommentTag::Note => "note",
            CommentTag::Decision => "decision",
            CommentTag::SeeAlso => "see_also",
        }
    }
}

pub const ALL_COMMENT_TAGS: &[CommentTag] = &[
    CommentTag::Todo,
    CommentTag::Fixme,
    CommentTag::Note,
    CommentTag::Decision,
    CommentTag::SeeAlso,
];
