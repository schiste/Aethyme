use std::env;
use std::io::Write;
use std::path::{Path, PathBuf};

#[path = "aethyme-engine-cli/daemon.rs"]
mod daemon;
#[path = "aethyme-engine-cli/daemon_control.rs"]
mod daemon_control;
#[path = "aethyme-engine-cli/explain.rs"]
mod explain;
#[path = "aethyme-engine-cli/map_build.rs"]
mod map_build;
#[path = "aethyme-engine-cli/options.rs"]
mod options;
#[path = "aethyme-engine-cli/profiler.rs"]
mod profiler;
#[path = "aethyme-engine-cli/profiler_report.rs"]
mod profiler_report;
#[path = "aethyme-engine-cli/shared_commands.rs"]
mod shared_commands;
#[path = "aethyme-engine-cli/store_index.rs"]
mod store_index;
#[cfg(unix)]
use daemon::run_daemon_subcommand;
#[cfg(unix)]
use daemon_control::{daemon_status_action, daemon_stop_action};
use explain::print_explanation;
use map_build::{build_map, build_map_with_profile, legacy_pass_removed_error};
use options::{file_path_from_id, has_flag, read_option, read_options};
use shared_commands::{
    print_version, run_explore_via_shared_cli, run_verify_targets_via_shared_cli,
};
use store_index::index_to_store;

#[cfg(feature = "dhat-heap")]
#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

use aethyme_engine::graph::activation::{
    hormone_profile, spread_activation_redb, spread_from_seed_redb,
};
use aethyme_engine::graph::analyzers::analyze_dead_code;
use aethyme_engine::graph::anchors::resolve_anchors_redb;
use aethyme_engine::graph::facts::{function_usage_fact, public_function_facts};
use aethyme_engine::graph::navigation::{
    callees_view_redb, callers_view_redb, children_view_redb, configs_view_redb, docs_view_redb,
    graph_expand_view_redb, graph_overview_view_redb, node_view_redb, parents_view_redb,
    task_anchors_view_redb, task_expand_view_redb, task_next_view_redb, task_scope_view_redb,
};
use aethyme_engine::graph::neighborhood::impact_frontier_redb;
use aethyme_engine::graph::search::symbol_search_redb;
use aethyme_engine::graph::usage_boundary::analyze_usage_boundary_scope_first_redb;
use aethyme_engine::map::RepositoryMap;
use aethyme_engine::model::repository::RepositoryNode;
use aethyme_engine::model::task::TaskInput;
use aethyme_engine::pipeline::{build_context_pack_redb, build_context_pack_with_content_redb};
use aethyme_engine::store::redb::graph_store::{GraphStore, NeighborDirection, OverviewV2Limits};
use aethyme_engine::workspace::{build_workspace_graph, cross_repo_blast_radius};

#[path = "aethyme-engine-cli/inspection.rs"]
mod inspection;
use inspection::{build_profile_command, inspect_command, warm_command};
#[path = "aethyme-engine-cli/index_command.rs"]
mod index_command;
use index_command::index_command;
#[path = "aethyme-engine-cli/search.rs"]
mod search;
use search::{impact_command, symbol_batch_command, symbol_command};
#[path = "aethyme-engine-cli/graph_family.rs"]
mod graph_family;
use graph_family::{
    graph_callers_command, graph_children_command, graph_node_command, graph_parents_command,
};
#[path = "aethyme-engine-cli/graph_attached.rs"]
mod graph_attached;
use graph_attached::{
    graph_callees_command, graph_configs_command, graph_docs_command, graph_expand_command,
};
#[path = "aethyme-engine-cli/overview.rs"]
mod overview;
use overview::{graph_overview_command, query_areas_command, query_overview_command};
#[path = "aethyme-engine-cli/pack_commands.rs"]
mod pack_commands;
use pack_commands::{context_command, explain_command, pack_command};
#[path = "aethyme-engine-cli/task_views.rs"]
mod task_views;
use task_views::{
    task_anchors_command, task_expand_command, task_next_command, task_scope_command,
};
#[path = "aethyme-engine-cli/localize.rs"]
mod localize;
use localize::task_localize_command;
#[path = "aethyme-engine-cli/activation.rs"]
mod activation;
use activation::{activate_command, activate_from_command};
#[path = "aethyme-engine-cli/workspace_commands.rs"]
mod workspace_commands;
use workspace_commands::{workspace_blast_radius_command, workspace_inspect_command};
#[path = "aethyme-engine-cli/facts.rs"]
mod facts;
use facts::{facts_function_usage_command, facts_public_functions_command};
#[path = "aethyme-engine-cli/analysis.rs"]
mod analysis;
use analysis::{analyze_dead_code_command, analyze_usage_boundary_command};
#[path = "aethyme-engine-cli/prompt.rs"]
mod prompt;
use prompt::prompt_command;
#[path = "aethyme-engine-cli/neighbors.rs"]
mod neighbors;
use neighbors::{deps_command, importers_command};
#[path = "aethyme-engine-cli/callers.rs"]
mod callers;
use callers::callers_command;

#[derive(Clone, Copy)]
enum FragmentBuildMode {
    /// Use committed fragments. The legacy pass pipeline was removed
    /// in 4.7.12, so missing fragments are a build error.
    Prefer,
    /// Legacy diagnostic spelling; equivalent to `Prefer` after 4.7.12.
    Force,
}

impl FragmentBuildMode {
    fn from_flags(no_fragments: bool, legacy_from_fragments: bool) -> Result<Self, String> {
        if no_fragments && legacy_from_fragments {
            return Err(legacy_pass_removed_error());
        }
        if no_fragments {
            Err(legacy_pass_removed_error())
        } else if legacy_from_fragments {
            Ok(Self::Force)
        } else {
            Ok(Self::Prefer)
        }
    }
}

fn main() {
    aethyme_engine::build_identity::install(
        env!("AETHYME_GIT_REVISION"),
        env!("AETHYME_GIT_COMMIT"),
    );
    #[cfg(feature = "dhat-heap")]
    let _profiler = dhat::Profiler::new_heap();

    if let Err(message) = run() {
        eprintln!("{message}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        return Err("missing command".to_string());
    }

    let no_cache = has_flag(&args, "--no-cache");
    let no_fragments = has_flag(&args, "--no-fragments");
    let legacy_from_fragments = has_flag(&args, "--from-fragments");
    // Phase 4.7.12: the on-disk graph is the only build source.
    // `--from-fragments` remains a compatibility spelling;
    // `--no-fragments` errors because the rollback path is gone.
    let fragment_mode = FragmentBuildMode::from_flags(no_fragments, legacy_from_fragments)?;
    let command = args.remove(0);
    if matches!(command.as_str(), "-V" | "--version") {
        print_version();
        return Ok(());
    }
    match command.as_str() {
        "daemon" => {
            #[cfg(unix)]
            {
                return run_daemon_subcommand(&args, no_cache, fragment_mode);
            }
            #[cfg(not(unix))]
            {
                return Err("engine daemon is not yet supported on this platform".into());
            }
        }
        "explore" => return run_explore_via_shared_cli(&args),
        "verify-targets" => return run_verify_targets_via_shared_cli(&args),
        "inspect" => inspect_command(&args, no_cache, fragment_mode)?,
        "build-profile" => build_profile_command(&args, no_cache, fragment_mode)?,
        "symbol" => symbol_command(&args)?,
        "symbol-batch" => symbol_batch_command(&args)?,
        "graph-node" => graph_node_command(&args)?,
        "graph-children" => graph_children_command(&args)?,
        "graph-parents" => graph_parents_command(&args)?,
        "graph-callers" => graph_callers_command(&args)?,
        "graph-callees" => graph_callees_command(&args)?,
        "graph-docs" => graph_docs_command(&args)?,
        "graph-configs" => graph_configs_command(&args)?,
        "graph-expand" => graph_expand_command(&args)?,
        "graph-overview" => graph_overview_command(&args)?,
        "impact" => impact_command(&args)?,
        "pack" | "task-pack" => pack_command(&args)?,
        "context" | "task-context" => context_command(&args)?,
        "task-anchors" => task_anchors_command(&args)?,
        "task-scope" => task_scope_command(&args)?,
        "task-next" => task_next_command(&args)?,
        "task-localize" => task_localize_command(&args)?,
        "task-expand" => task_expand_command(&args)?,
        "explain" | "task-explain" => explain_command(&args)?,
        "workspace-inspect" => workspace_inspect_command(&args)?,
        "activate" => activate_command(&args)?,
        "activate-from" => activate_from_command(&args)?,
        "workspace-blast-radius" => workspace_blast_radius_command(&args)?,
        "facts-public-functions" => facts_public_functions_command(&args, no_cache, fragment_mode)?,
        "facts-function-usage" => facts_function_usage_command(&args, no_cache, fragment_mode)?,
        "analyze-dead-code" => analyze_dead_code_command(&args, no_cache, fragment_mode)?,
        "analyze-usage-boundary" => analyze_usage_boundary_command(&args)?,
        "warm" => warm_command(&args, no_cache, fragment_mode)?,
        "index" => index_command(&args, no_cache, fragment_mode)?,
        "prompt" => prompt_command(&args, no_cache, fragment_mode)?,
        "query-areas" => query_areas_command(&args)?,
        "importers" => importers_command(&args)?,
        "deps" => deps_command(&args)?,
        "callers" => callers_command(&args)?,
        "query-overview" => query_overview_command(&args)?,
        other => return Err(format!("unsupported command: {other}")),
    }
    Ok(())
}

/// Per-stage wall-time profiler for one engine command.
///
/// Diagnostic for "where does the time actually go?" The profiler reports
/// stage timings to stderr so command-specific work can be separated from
/// shared setup. `task-localize --profile` uses it for redb-backed navigation
/// latency, while `index --profile` uses it for Redb materialization.
///
/// Output line example (only when `--profile` is set):
///   [profile] task-localize: redb_open=18ms task_parse=0ms anchors=210ms \
///             scope=830ms next=305ms json_render=12ms total=13837ms
enum StageEntry {
    Top {
        name: String,
        ms: u128,
    },
    Sub {
        parent: String,
        name: String,
        ms: u128,
    },
}

struct StageProfiler {
    command: &'static str,
    enabled: bool,
    stages: Vec<StageEntry>,
    started_at: std::time::Instant,
}
