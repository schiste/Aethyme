//! Writes: the typed insert wrappers that own each node kind's table and
//! secondary-index contract, and the rotating `IndexSession`.

use super::*;

mod code_rows;
mod keys;
mod other_rows;
mod session_commit;
mod session_rows;
mod session_symbols;
mod tree_rows;
pub use code_rows::{insert_class, insert_config, insert_doc, insert_function};
pub(super) use keys::{split_symbol_components, symbol_components, symbol_index_key};
pub use other_rows::{insert_edge, insert_risk, insert_surface, insert_unresolved};
pub use tree_rows::{insert_area, insert_directory, insert_file, insert_repository};

/// One open redb write transaction that accepts many node/edge inserts and
/// commits/rotates based on a policy.
///
/// "Op" counts every primary-table or adjacency insert; secondary-index
/// updates are folded into the parent op (one logical edge insert =
/// 2 adjacency rows, counted as 1 op). Bytes count actual bincode payload.
pub struct IndexSession<'db> {
    pub(super) db: &'db Database,
    pub(super) txn: Option<WriteTransaction>,
    pub(super) durability: IndexDurability,
    pub(super) ops_since_rotate: usize,
    pub(super) bytes_since_rotate: usize,
}
