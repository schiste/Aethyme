//! Pins the declaration order of the data-carrying enums that bincode stores by
//! position. A new variant goes at the very end of its enum and at the end of
//! its list here; `determinism.rs` covers `NodeKind` and `EdgeKind`.

use aethyme_graph_schema::{EdgeAttributes, Node};
use serde::de::DeserializeOwned;

const NODE: &[&str] = &[
    "directory",
    "file",
    "module",
    "non_code_file",
    "repository",
    "package",
    "function",
    "lambda",
    "method",
    "class",
    "enum",
    "interface",
    "struct",
    "trait",
    "type_alias",
    "expression",
    "field",
    "global_variable",
    "parameter",
    "statement",
    "comment",
    "config_value",
    "doc_section",
    "docstring",
    "unresolved_symbol",
    "behavior_test_surface",
    "cli_surface",
    "credential_operation",
    "job_surface",
    "middleware_installation",
    "proxy_surface",
    "queue_surface",
    "route_surface",
    "webhook_surface",
    "worker_surface",
];

const EDGE_ATTRIBUTES: &[&str] = &[
    "contains",
    "defines",
    "imports",
    "calls",
    "implements",
    "inherits",
    "reads",
    "uses",
    "writes",
    "mocks",
    "tests",
    "configures",
    "decides",
    "deprecates",
    "documents",
    "references",
    "authorizes",
    "exposes",
    "forwards_to",
    "installs_middleware",
    "issues_credential",
    "stores_credential",
    "uses_credential",
    "validates_credential",
    "rewrites_header",
    "tested_by",
];

/// Serde names a tagged enum's variants, in declaration order, when it is
/// given one that does not exist.
fn declared<T: DeserializeOwned + std::fmt::Debug>() -> Vec<String> {
    let error = serde_json::from_str::<T>(r#"{"unknown":null}"#).unwrap_err();
    let message = error.to_string();
    let quoted = message.split('`').skip(3).step_by(2);
    quoted.map(str::to_owned).collect()
}

#[test]
fn node_variants_keep_their_positions() {
    assert_eq!(declared::<Node>(), NODE);
}

#[test]
fn edge_attribute_variants_keep_their_positions() {
    assert_eq!(declared::<EdgeAttributes>(), EDGE_ATTRIBUTES);
}
