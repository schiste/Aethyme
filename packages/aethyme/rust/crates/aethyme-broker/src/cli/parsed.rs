//! The parsed command line.

use super::*;

/// Cloned per pull request by `review tick`, which routes many of them from one
/// parse of one command line.
#[derive(Clone)]
pub(super) struct Parsed {
    pub(super) read_only_snapshot: bool,
    /// `read_only_snapshot` was set only because this is routine status (not
    /// by a compatibility read-only open): such a status
    /// still keeps broker storage untouched, but may start the scheduled GC
    /// service's background rebind.
    pub(super) routine_status_snapshot: bool,
    /// Why `read_only_snapshot` is set; refusals quote it.
    pub(super) read_only_compatibility: Option<ReadOnlyCompatibility>,
    /// `status --summary`: skip the per-session lease refresh (#182).
    pub(super) summary: bool,
    /// `status --compact`: the default JSON form since compact became the
    /// default; still accepted, and refused only beside `--full`.
    pub(super) compact: bool,
    pub(super) session_view: bool,
    /// `status --full`: the full `StatusView` document.
    pub(super) full: bool,
    pub(super) status_revision: Option<String>,
    pub(super) refresh: bool,
    pub(super) positional: Vec<String>,
    pub(super) task: Option<String>,
    pub(super) cmd: Option<String>,
    pub(super) target: Option<String>,
    pub(super) repository: Option<String>,
    /// Explicit review target. Unlike `--pr`, this is only meaningful on
    /// `start` and `start-agent`, where it refuses an integration-tip lane.
    pub(super) pull_request: Option<i64>,
    pub(super) scope: Option<String>,
    pub(super) effect: Option<String>,
    pub(super) outcome: Option<String>,
    pub(super) inspect_remote: bool,
    pub(super) reason: Option<String>,
    pub(super) agent: Option<String>,
    pub(super) repo_name: Option<String>,
    pub(super) tab_name: Option<String>,
    pub(super) short_name: Option<String>,
    pub(super) ai_provider: Option<String>,
    pub(super) pr_number: Option<i64>,
    pub(super) open_pr: bool,
    pub(super) preverify: bool,
    /// `push --plan`: describe the push and do not push.
    pub(super) push_plan: bool,
    pub(super) session: Option<i64>,
    pub(super) to_session: Option<i64>,
    /// `note send --from automation:<name>` (#1238).
    pub(super) note_from: Option<String>,
    /// `note ack --automation-id`.
    pub(super) automation_note_id: Option<i64>,
    pub(super) cross_session: Option<i64>,
    pub(super) ref_write_acknowledged: bool,
    pub(super) note_id: Option<i64>,
    /// Opaque durable guarded-exec receipt id.
    pub(super) exec_receipt: Option<String>,
    pub(super) message: Option<String>,
    pub(super) entry: Option<i64>,
    pub(super) confirm: Option<String>,
    pub(super) broker_bin: Option<PathBuf>,
    pub(super) operation: Option<String>,
    pub(super) before: Option<i64>,
    pub(super) limit: Option<u32>,
    /// `gc trash drain --max-minutes`.
    pub(super) max_minutes: Option<u32>,
    pub(super) detail: bool,
    pub(super) active: bool,
    pub(super) status: Option<String>,
    pub(super) provider: Option<String>,
    pub(super) adapter: Option<String>,
    pub(super) worker: Option<String>,
    pub(super) policy: Option<String>,
    pub(super) error_code: Option<String>,
    pub(super) watch_id: Option<i64>,
    /// `deliveries subscribe --repo-watch`: a repository watch id (#606).
    pub(super) repo_watch_id: Option<i64>,
    /// `watch repo start` filters and options (#606).
    pub(super) include_drafts: bool,
    pub(super) include_existing: bool,
    pub(super) exclude_authors: Option<String>,
    pub(super) auto_watch: bool,
    pub(super) generation: Option<i64>,
    pub(super) events: Option<String>,
    pub(super) ttl_seconds: Option<i64>,
    /// `leases wait --timeout`, `finish --timeout`, and `exec --timeout` values, in seconds.
    pub(super) timeout_seconds: Option<u64>,
    pub(super) wait: Option<String>,
    pub(super) since: Option<i64>,
    pub(super) kind: Option<String>,
    pub(super) keep_days: Option<i64>,
    /// `insights --days`: reporting window in days. `0` means all history.
    pub(super) days: Option<i64>,
    /// `broker metrics --window`: duration such as `24h` or `7d`.
    pub(super) window: Option<String>,
    pub(super) scorecard: Option<String>,
    /// `broker metrics --format`: `json` or `table`.
    pub(super) output_format: Option<String>,
    /// `insights --session-limit`: cap on per-session rows.
    pub(super) session_limit: Option<i64>,
    /// `insights --pull-request-limit`: cap on per-pull-request rows.
    pub(super) pull_request_limit: Option<i64>,
    pub(super) seconds: Option<u64>,
    pub(super) upstream: Option<String>,
    pub(super) base: Option<String>,
    pub(super) head: Option<String>,
    /// `proof stats --lane`: `breeze` (default), `flight` or `cert`.
    pub(super) lane: Option<String>,
    pub(super) resolution_file: Option<PathBuf>,
    pub(super) tabs_file: Option<PathBuf>,
    pub(super) review_type: Option<String>,
    pub(super) review_state: Option<String>,
    pub(super) note: Option<String>,
    pub(super) verdict: Option<String>,
    pub(super) completed_for_commit: Option<String>,
    pub(super) reviewer_provider: Option<String>,
    pub(super) reviewer_model: Option<String>,
    /// Read the change from the provider rather than the working directory.
    ///
    /// `review run` normally describes the checkout it is standing in. A tick
    /// visits many pull requests and stands in none of them, so it asks the
    /// provider for the files and commit messages instead.
    pub(super) from_provider: bool,
    /// `review boundary-check --worktree-policy`: read the policy from the
    /// working tree rather than the base commit.
    pub(super) worktree_policy: bool,
    /// `review boundary-check --report-existing`: list the forbidden imports
    /// already on the default branch instead of measuring a change.
    pub(super) report_existing: bool,
    pub(super) write_resolution_template: Option<PathBuf>,
    pub(super) worktree: Option<PathBuf>,
    pub(super) title: Option<String>,
    /// `issues upsert --fingerprint`: the outcome key (#1238).
    pub(super) fingerprint: Option<String>,
    /// `issues upsert --body-file`.
    pub(super) body_file: Option<PathBuf>,
    /// `issues upsert --label`, repeatable.
    pub(super) labels: Vec<String>,
    /// `issues upsert --resolve`.
    pub(super) resolve: bool,
    /// `outcomes report --source` (#1238).
    pub(super) outcome_source: Option<String>,
    /// `outcomes report --failed`.
    pub(super) outcome_failed: bool,
    /// `outcomes report --recovered`.
    pub(super) outcome_recovered: bool,
    /// `outcomes report --key`.
    pub(super) outcome_key: Option<String>,
    /// `owners --commits`: the landed range to resolve (#1238).
    pub(super) commits: Option<String>,
    pub(super) output: Option<PathBuf>,
    pub(super) grant_out: Option<PathBuf>,
    pub(super) cleanup_command: Option<String>,
    pub(super) form: Option<PathBuf>,
    pub(super) follow: bool,
    pub(super) json: bool,
    pub(super) force: bool,
    pub(super) check: bool,
    pub(super) dispatch: bool,
    pub(super) reuse: bool,
    /// `start --new`: never reuse an idle or parked session of the same work.
    pub(super) new_session: bool,
    /// `start --adopt`: register an existing worktree (formerly `adopt`).
    pub(super) adopt: bool,
    pub(super) replace_stale: bool,
    /// `--take-over`: move a session held by another live agent to this one.
    pub(super) take_over: bool,
    /// `start --stack-on <session>`: start on top of that session's branch.
    pub(super) stack_on: Option<i64>,
    /// `sync --unstack`: move a stacked session onto the default branch.
    pub(super) unstack: bool,
    pub(super) all: bool,
    pub(super) all_cleaned: bool,
    pub(super) closed_before_ms: Option<i64>,
    pub(super) cleanup_after_session: Option<i64>,
    pub(super) cleanup_batch: bool,
    pub(super) allow_adopted: bool,
    /// `--archive-ignored-directories`: a resolve plan archives ignored
    /// directories nothing catalogues as regenerable file by file instead
    /// of refusing.
    pub(super) archive_ignored_directories: bool,
    pub(super) retire: bool,
    pub(super) archive: bool,
    pub(super) abandon: bool,
    pub(super) duplicate_of: Option<i64>,
    pub(super) keep_worktree: bool,
    pub(super) chau7: bool,
    pub(super) fix_version: bool,
    pub(super) with_gate: bool,
    pub(super) apply: bool,
    /// `resources pressure --reclaim-mcp` with `--idle-hours <n>`.
    pub(super) reclaim_mcp: bool,
    pub(super) idle_hours: Option<u64>,
    /// `resources run --units`: the share of the host build pool.
    pub(super) units: Option<u32>,
    /// `main-checkout rescue --fetch`: fetch the default branch first.
    pub(super) fetch: bool,
    pub(super) dry_run: bool,
    /// `proof run --detach`: start the run in the background and return.
    pub(super) detach: bool,
    pub(super) include_active_gate_cache: bool,
    pub(super) exclude_orphans: bool,
    /// `gc plan`/`gc apply`: request exhaustive inventory instead of the
    /// default deadline-bound operator scan.
    pub(super) full_scan: bool,
    pub(super) service_directory: Option<PathBuf>,
    pub(super) request_key: Option<String>,
    pub(super) deadline_ms: Option<i64>,
    /// `worktrees --measure`: walk every checkout instead of a budget.
    pub(super) measure: bool,
    /// `gates affected --timings`: emit the timing object instead of the array.
    pub(super) timings: bool,
    pub(super) destructive: bool,
    pub(super) no_wait: bool,
    pub(super) allow_parallel: bool,
    pub(super) queue_timeout_seconds: Option<u64>,
    pub(super) sync_integration: bool,
    pub(super) allow_main_checkout: bool,
    pub(super) no_cache: bool,
    pub(super) probe: bool,
    pub(super) only: Option<String>,
    pub(super) stdout: bool,
    pub(super) include_task: bool,
    pub(super) offline: bool,
    pub(super) required_mode: Option<String>,
    pub(super) planned_paths: Vec<String>,
    pub(super) declared_scopes: Vec<String>,
    pub(super) exec_command: Vec<String>,
    pub(super) non_interactive: bool,
    /// `merge-chain` tuning: merge method, poll interval, timeouts, gates workflow.
    pub(super) merge_chain: MergeChainFlags,
    /// Every flag spelled on the command line, in order, as written (`--` for
    /// the command separator). `validate_flags` checks these against the
    /// subcommand's entry in `FLAG_RULES`.
    pub(super) given_flags: Vec<String>,
}
