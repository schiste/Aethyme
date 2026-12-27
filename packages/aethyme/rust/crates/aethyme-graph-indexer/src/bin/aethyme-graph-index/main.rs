//! `aethyme-graph-index` CLI — runs the indexer against a repo
//! and writes per-file fragments + per-module index shards under
//! `.aethyme/graph/`.
//!
//! Usage:
//!
//! ```text
//! aethyme-graph-index \
//!     --repo-root /path/to/repo \
//!     --repo-name my-repo \
//!     --engine-version 0.1.0
//! ```
//!
//! Exit codes:
//!   0 — success, summary printed to stdout
//!   1 — indexing failed; error printed to stderr
//!   2 — argument validation failed (clap-default)

use aethyme_graph_indexer::{
    IndexRepoSummary, IndexerContext, LinkSummary, WalkOptions, index_repo_to_disk, link_repo,
};
use aethyme_graph_storage::{bootstrap_repo, committed_source_tree_digest};
use clap::Parser;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::time::Instant;

mod summary;

use summary::emit_json_summary;
use summary::emit_text_summary;

/// Indexes a source repository into the Aethyme graph format.
///
/// Walks the repo, dispatches each code file to its registered
/// language indexer, and writes per-file binary fragments plus
/// per-module NDJSON index shards under `<repo-root>/.aethyme/
/// graph/`. The layout is the committed-artifact form locked in
/// Phase 2 (per `docs/architecture/graph-schema.md` §5).
#[derive(Parser, Debug)]
#[command(
    name = "aethyme-graph-index",
    about = "Index a source repo into per-file binary fragments + per-module NDJSON shards.",
    long_about = None,
)]
struct Cli {
    /// Absolute path to the repo root. Source files are
    /// discovered relative to this path.
    #[arg(long, value_name = "PATH")]
    repo_root: PathBuf,

    /// Stable repo namespace identifier. Used as the `<repo>`
    /// component of every NodeId. Must not contain `:`.
    #[arg(long, value_name = "NAME")]
    repo_name: String,

    /// Engine version string written to `.aethyme/engine-version`
    /// and stored on the context. CI uses this for the
    /// parser-version-drift check.
    #[arg(long, value_name = "VERSION")]
    engine_version: String,

    /// Skip the bootstrap step (creating `.aethyme/graph/`,
    /// `.gitattributes`, `engine-version`). Use for re-indexing
    /// existing repos where the bootstrap already ran.
    #[arg(long)]
    skip_bootstrap: bool,

    /// Skip files larger than this many bytes (default 5 MiB,
    /// matching the library's WalkOptions default).
    #[arg(long, value_name = "BYTES")]
    max_file_size: Option<u64>,

    /// Repo-relative directory to skip during the walk (repeatable).
    /// Extends the default ignore list (.git/, node_modules/, etc.).
    #[arg(long = "extra-ignore", value_name = "DIR")]
    extra_ignore: Vec<String>,

    /// Print JSON summary instead of human-readable text. Useful
    /// when piping into eval harnesses or scripts.
    #[arg(long)]
    json: bool,

    /// Skip the post-index linker pass (Phase 4.5). The linker
    /// rewrites Imports edges that point at UnresolvedSymbol
    /// placeholders to point at the resolved concrete nodes; with
    /// this flag, placeholders are preserved as-is. Useful when
    /// you want to inspect raw stage-1 output, or when re-running
    /// the link step separately via `aethyme-graph-link`.
    #[arg(long)]
    skip_link: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("aethyme-graph-index: {e}");
            ExitCode::from(1)
        }
    }
}

fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    // Validate the context FIRST so a bad --repo-root (relative
    // path, empty repo_name, etc.) doesn't cause bootstrap_repo to
    // create directories at unexpected locations before bailing.
    // The 2026-05-15 fix: previously bootstrap ran first, and a
    // relative repo-root would create `relative/<path>/.aethyme/`
    // under the CWD before the IndexerContext::new error surfaced.
    let ctx = IndexerContext::new(&cli.repo_name, cli.repo_root.clone(), &cli.engine_version)?;
    let ctx = match committed_revision(ctx.repo_root()) {
        Some(revision) => {
            let ctx = ctx.with_source_revision(&revision)?;
            match committed_source_tree_digest(ctx.repo_root(), &revision) {
                Ok(tree_digest) => ctx.with_source_tree_digest(&tree_digest)?,
                Err(_) => ctx,
            }
        }
        None => ctx,
    };

    if !cli.skip_bootstrap {
        bootstrap_repo(ctx.repo_root(), &cli.engine_version)?;
    }

    let options = WalkOptions {
        extra_ignore_dirs: cli.extra_ignore.clone(),
        max_file_size_bytes: cli.max_file_size,
    };

    let started = Instant::now();
    let summary = index_repo_to_disk(&ctx, &options)?;
    let index_elapsed = started.elapsed();

    // Phase 4.5: run the linker by default. Edge-rewriting is
    // fast (in-memory symbol index + rayon-parallel fragment
    // rewrite) and produces the cross-file edges most consumers
    // expect. `--skip-link` opts out for tooling that needs to
    // inspect raw stage-1 output.
    let link_summary = if cli.skip_link {
        None
    } else {
        let started_link = Instant::now();
        let s = link_repo(&ctx)?;
        eprintln!(
            "aethyme-graph-index: linker resolved {}/{} placeholders, rewrote {} edges in {:.2}s",
            s.placeholders_resolved,
            s.placeholders_seen,
            s.edges_rewritten,
            started_link.elapsed().as_secs_f64(),
        );
        Some(s)
    };
    let elapsed = started.elapsed();

    if cli.json {
        emit_json_summary(
            &summary,
            elapsed.as_millis() as u64,
            index_elapsed.as_millis() as u64,
            link_summary.as_ref(),
        );
    } else {
        emit_text_summary(&summary, &elapsed);
    }

    Ok(())
}

/// Bind standalone indexing output only when the source checkout is clean.
/// A dirty worktree must not publish an artifact claiming to describe HEAD.
fn committed_revision(repo: &std::path::Path) -> Option<String> {
    let status = Command::new("git")
        .args(["status", "--porcelain", "--untracked-files=all"])
        .current_dir(repo)
        .output()
        .ok()?;
    if !status.status.success() || !status.stdout.is_empty() {
        return None;
    }
    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(repo)
        .output()
        .ok()?;
    if !head.status.success() {
        return None;
    }
    let revision = String::from_utf8(head.stdout).ok()?.trim().to_owned();
    (!revision.is_empty()).then_some(revision)
}
