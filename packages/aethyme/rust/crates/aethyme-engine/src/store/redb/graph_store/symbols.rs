//! Symbol search: exact, prefix, component and path-component lookups,
//! candidate scoring, task anchors and usage-boundary seeds.

use super::*;

mod anchors;
mod component_ids;
mod find;
mod matching;
mod name_ids;
mod score;
mod variants;
pub(super) use anchors::{task_anchor_candidates_from, usage_boundary_candidates_from};
pub(super) use component_ids::{
    collect_symbol_ids_for_component, collect_symbol_ids_for_component_prefix,
    collect_symbol_ids_for_path_component, collect_symbol_ids_for_path_component_prefix,
};
pub(super) use find::{
    find_symbols_from, merge_symbol_candidate, push_unique_string, symbol_query_tokens,
};
pub(super) use matching::symbols_matching_from;
pub(super) use name_ids::{
    collect_symbol_ids_for_exact_name, collect_symbol_ids_for_name_prefix, stem_prefix,
};
pub(super) use score::{add_symbol_candidates_for_ids, score_symbol_candidate};
pub(super) use variants::{
    basename_without_extension, shares_stem, symbol_query_exact_variants,
    symbol_query_index_variants,
};
