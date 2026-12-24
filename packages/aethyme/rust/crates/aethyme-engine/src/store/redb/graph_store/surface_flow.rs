//! Surface/Flow reads: entrypoints, surface paths, credential flows,
//! middleware and forwarding chains, behavior tests, subsystems and
//! task-class coverage.

use super::*;

mod candidates;
mod chains;
mod coverage;
mod covering_tests;
mod edge_kinds;
mod entrypoints;
mod generic_terms;
mod node_kinds;
mod steps;
mod subsystems;
mod terms;
pub(super) use candidates::{node_display_from_symbol, surface_flow_candidates_from};
pub(super) use chains::{forwarding_chain_for_surface_from, middleware_chain_for_route_from};
pub(super) use coverage::coverage_for_task_class_from;
pub(super) use covering_tests::{behavior_tests_for_task_from, tests_for_surface_or_symbol_from};
pub(super) use edge_kinds::{
    credential_edge_kinds, middleware_edge_kinds, relation_kinds_for_node_from,
    surface_flow_edge_kinds,
};
pub(super) use entrypoints::{
    credential_flow_candidates_from, entrypoints_for_task_from, surface_paths_for_behavior_from,
};
pub(super) use generic_terms::{
    generic_credential_term, generic_entrypoint_term, generic_surface_term,
};
pub(super) use node_kinds::{
    is_credential_candidate_kind, is_ingress_candidate_kind, is_surface_or_file_kind,
};
pub(super) use steps::{insert_chain_step, relation_steps_for_node_from, resolve_query_nodes_from};
pub(super) use subsystems::subsystems_matching_from;
pub(super) use terms::{bounded_query_terms, node_text_matches_term, push_unique_edge_kind};

pub(super) const FLOW_QUERY_LIMIT: usize = 50;
pub(super) const FLOW_EDGE_LOOKUP_LIMIT: usize = 128;
pub(super) const FLOW_CHAIN_ROOT_LIMIT: usize = 8;
pub(super) const FLOW_CHAIN_STEP_LIMIT: usize = 32;
pub(super) const FLOW_CHAIN_DEPTH_LIMIT: usize = 4;
pub(super) const SUBSYSTEM_NODE_LIMIT: usize = 6;
