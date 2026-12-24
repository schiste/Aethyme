//! Non-code node kinds: DocSection, Docstring, Comment, ConfigValue.
//!
//! Required fields per schema doc §3.5. These are the
//! documentation-as-graph kinds — they let edges like `Documents`,
//! `Decides`, `References`, and `Configures` connect doc / comment /
//! config content into the code graph.

mod comment;
mod config_value;
mod doc_section;
mod docstring;

pub use comment::{ALL_COMMENT_TAGS, Comment, CommentConstructionError, CommentTag};
pub use config_value::{ConfigValue, ConfigValueConstructionError};
pub use doc_section::{DocSection, DocSectionConstructionError};
pub use docstring::{Docstring, DocstringConstructionError};
