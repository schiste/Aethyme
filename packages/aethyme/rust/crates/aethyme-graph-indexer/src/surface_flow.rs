//! Generic Surface/Flow extractors.
//!
//! This module adds behavior-level graph facts that ordinary symbol parsers
//! miss: ingress routes, worker/proxy surfaces, middleware installation,
//! credential operations, and tests tied to live auth behavior. The first pass
//! is intentionally framework-agnostic line scanning with small adapters for
//! common Django, JS/TS worker, deployment config, and test idioms.

use crate::context::IndexerContext;
use crate::filesystem::IndexedFile;
use crate::language::{LanguageIndexError, LanguageIndexResult};
use aethyme_graph_schema::{
    Confidence, Edge, EdgeAttributes, EdgeKind, Node, NodeId, NodeKind, Source, SourceRange,
    SurfaceFlowNode,
};
use std::collections::{BTreeMap, BTreeSet};

mod behavior;
mod builder;
mod credentials;
mod deployment;
mod django;
mod javascript;
mod lines;
mod names;
mod output;
mod scan;
mod values;

use behavior::extract_behavior_tests;
use behavior::is_test_path;
use credentials::contains_credential_term;
use credentials::extract_credential_lifecycle_line;
use credentials::is_auth_decorator;
use credentials::looks_like_credential_issue;
use credentials::looks_like_credential_store;
use credentials::looks_like_credential_validation;
use deployment::extract_config_iac;
use deployment::is_deployment_config_path;
use django::extract_python_django;
use javascript::extract_js_ts;
use lines::compact_name;
use lines::find_line;
use names::callable_name;
use names::header_mutation_name;
use names::js_route_call;
use names::worker_name_for_path;
use output::node_for_kind;
pub use scan::index_file;
pub use scan::should_scan;
use values::config_value_after_separator;
use values::first_quoted_value;
use values::quoted_values;

struct SurfaceBuilder<'a> {
    ctx: &'a IndexerContext,
    indexed: &'a IndexedFile,
    file_id: NodeId,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    seen_nodes: BTreeSet<String>,
    seen_edges: BTreeSet<(String, String, EdgeKind)>,
}
