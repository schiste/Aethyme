pub mod analyze_cli;
pub mod build_identity;
pub mod cli_args;
pub mod cli_error;
pub mod context;
pub mod context_pack;
#[cfg(unix)]
pub mod daemon;
pub mod deps;
pub mod explore;
pub mod explore_brief;
pub mod explore_cli;
pub mod facts_cli;
pub mod graph;
pub mod graph_cli;
pub mod index_store;
pub mod json;
pub mod map;
pub mod model;
pub mod phase_spans;
pub mod pipeline;
pub mod query_cli;
pub mod repo;
pub mod repo_cli;
pub mod snippets;
pub mod source_staleness;
pub mod store;
pub mod task_cli;
pub mod verify_targets_cli;
pub mod workspace;

/// Disabled knowledge protocol shared by CLI, MCP and local integrations.
pub mod knowledge_service;
