//! Whether two changes are the same patch.

use super::*;

mod arguments;
mod cherry;
mod cherry_cache;
mod patch_ids;
mod paths_equal;
mod signatures;

pub(super) use arguments::{
    PATCH_ID_ARGS, PINNED_DIFF_FORMAT_ARGS, first_parent_patch_id_log_args, patch_id_diff_args,
};
pub use cherry::CherrySide;
pub(crate) use cherry::PairedCherryMarks;
pub(crate) use cherry_cache::PatchIdCache;
use cherry_cache::{ChangedPathSignature, MAX_PATCH_ID_CACHE_ENTRIES};
