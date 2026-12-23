//! CLI for `aethyme broker ...` — a thin client of [`crate::Broker`].
//!
//! Owned by the broker crate (not the router binary) so the command
//! surface and the library evolve together; the `aethyme` router just
//! dispatches here. Contract: no logic beyond argument parsing and
//! rendering, and every command has a `--json` form whose shape comes
//! from the library's serializable types (#32).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::broker::Broker;
use crate::cli_output::out;

mod advance;
mod boundary_check;
mod event_watch;
mod flags;
mod gates;
mod gc_storage;
mod git_gh;
pub(crate) mod insights;
mod integration;
mod interrupted;
mod leases;
mod main_checkout;
mod main_graph;
mod merge_chain;
mod proof;
mod proof_check;
mod proof_comment;
mod proof_input;
mod proof_project;
mod proof_render;
mod render;
mod report;
mod resources;
mod review;
mod scorecard;
mod service;
mod session;
mod status;
mod status_compact;
pub(crate) mod status_extras;
mod status_revision;
mod submit;
mod surface;
mod telemetry;
pub use telemetry::{measure_engine_command, run_knowledge};

pub(crate) use telemetry::{
    output_measurement_opted_in as hook_metrics_enabled, record_hook_metric,
};
#[cfg(test)]
mod tests;
mod watch;

use flags::*;
use gates::*;
use gc_storage::*;
use git_gh::*;
use insights::*;
use integration::*;
use leases::*;
use merge_chain::*;
use render::*;
use report::*;
use resources::*;
use review::*;
use session::*;
use status::*;
use submit::*;
use telemetry::*;
use watch::*;

pub use surface::{
    ADVANCED_VERBS, PUBLIC_VERBS, REMOVED_SPELLING_RELEASE, Resolution, help_text, public_forms,
    removed_spelling_message, resolve, wants_help,
};

const RESOURCES_RECONCILE_USAGE: &str =
    "usage: aethyme broker advanced resources reconcile <lease-id> --confirm <generation> [--json]";
const OPERATIONS_RECONCILE_USAGE: &str = "usage: aethyme broker advanced operations reconcile \
     --operation <id|host-operation-id> (--outcome <succeeded|failed> | --inspect-remote) --reason <text> [--json]";
const OPERATIONS_SHOW_USAGE: &str =
    "usage: aethyme broker advanced operations show <id|host-operation-id> [--json]";
const OPERATIONS_STATS_USAGE: &str = "usage: aethyme broker advanced operations stats [--repo <canonical-id>] [--limit <n>] [--json]";
const EXEC_STATUS_USAGE: &str = "usage: aethyme broker advanced exec-status --session <id> [--receipt <32-hex-id> | --limit <1..100>] [--json]";
const ADVISORIES_SHOW_USAGE: &str = "usage: aethyme broker advanced advisories show <id> [--json]";
const ADVISORIES_ACK_USAGE: &str = "usage: aethyme broker advanced advisories ack <id> [--json]";
const ADVISORIES_SUPPRESS_USAGE: &str =
    "usage: aethyme broker advanced advisories suppress <id> [--json]";
const INTEGRATION_RECONCILE_USAGE: &str = "usage: aethyme broker advanced integration reconcile \
     --upstream <ref> [--resolution-file <path>] [--write-resolution-template <path>] \
     [--dry-run | --apply --confirm <sha256>] [--json]";

const USAGE: &str = "\
aethyme broker — coordinate concurrent AI agent sessions on this repository

Usage:
  aethyme init [--json]                (also: aethyme broker init)
      Guided setup: certify (read-only), then scaffold (deterministic,
      only-if-missing), then gates draft (adaptive, only when no
      gates.toml exists) — the three commands below in sequence, then a
      summary of what already existed vs what was created. Idempotent:
      a second run on the same repo changes nothing and says so.
  aethyme certify [--json]             (also: aethyme broker certify)
      The certification method: deterministic, strictly read-only checks
      (git version, repo, configs valid, gitignore contract, protocol,
      db integrity). Exits non-zero on failures — CI/cron-able as the
      recurring inspection. Never writes anything.
  aethyme broker readiness [--require <conflict-only|agent-ready|parallel-ready>] [--json]
      Interpret deterministic repository, broker, agent-context, validation,
      parallel-execution, graph, and upgrade facts into a typed readiness
      report. Inspection is offline and strictly read-only. By default every
      complete report exits zero; --require makes unmet readiness a CI failure.
  aethyme broker readiness plan [--repo <path>] [--local-only] [--resolution-file <path>] [--diff|--json]
  aethyme broker readiness apply [--repo <path>] [--local-only] [--resolution-file <path>] --confirm <plan-sha256> [--json]
  aethyme broker readiness recover [--repo <path>] --plan <plan-sha256> [--json]
      Plan exact safe repository repairs from committed HEAD, review their
      local diff, then apply only the confirmed digest through the shared
      repository-upgrade transaction. Recovery is explicit after interruption.
      There is no immediate --fix mode.
  aethyme broker scaffold [--json]
      Deterministic setup: ONLY what the broker needs, with content that
      is identical for every repo (config.toml skeleton, .gitignore
      block, broker database). Never overwrites. Certify + scaffold are
      the 'always exactly the same' pair — one reads, one writes.
  aethyme broker gates draft [--json]
      Adaptive (NOT scaffolding): sniff this repo's manifests and draft
      a gates.toml. Output depends on the repo — review it, then run
      certify.
  aethyme broker gates doctor [--probe] [--only <gate>] [--json]
      Inspect exact-HEAD gate quality without changing enforced selection.
      --probe explicitly runs all or one selected gate in a disposable
      detached worktree with ephemeral cache evidence and mutation capture.
  aethyme broker adopt [<path>] --task <text> [--short-name <name>] [--path <repo-path>]... [--agent <name-and-email>] [--repo-name <name>] [--tab-name <name>] [--ai-provider <provider>] [--reuse [--sync-integration]|--replace-stale] [--take-over] [--allow-main-checkout] [--json]
      Register an existing worktree (attach-first). Defaults to the
      current directory. A new session on the repository's main checkout is
      refused unless the operator explicitly passes --allow-main-checkout;
      use `broker start` for an isolated worktree. If the worktree already has a session:
      --reuse points it at a follow-up task with a fresh baseline (without
      --task it keeps its current one) and
      reports its relation to the current integration tip;
      --sync-integration requires --reuse and first fast-forwards a clean
      session worktree to the exact integration tip;
      --replace-stale closes it and registers fresh; policy may reclaim known ignored build artifacts;
      neither flag = error listing your options. Every --path is validated
      and recorded as an optional note of intent in the same transaction as
      create/reuse; editing needs no claim.
  aethyme broker close --session <id> [--abandon --reason <why> | --duplicate-of <session>] [--json]
      Low-level close. Retains the checkout and branch; policy may reclaim
      known ignored build artifacts. Does not check whether commits were
      submitted. Where the repository sets [delivery] push_session_branches,
      refuses while the session holds commits no remote has, unless
      --abandon --reason records that they are being left behind. Prefer
      finish for normal lifecycle use. Use --duplicate-of to report work
      avoided after identifying an overlapping session, from a clean, unchanged checkout.
  aethyme broker task [--session <id>] [--json]
      Show the session's task, and the one it began with when it changed.
      Without --session, the session of the current worktree.
  aethyme broker task --set <text> [--session <id>] [--take-over] [--json]
      Update the task when the goal changes. Peers, duplicate-work checks and
      the promotion commit read it, and agent hooks repeat it after a
      compaction. The baseline and owned commits stay as they are; use
      `start --reuse --task` for a follow-up task.
  aethyme broker heartbeat --session <id> [--json]
      Renew the exact current holder's task lease for long-running work.
      Guarded session commands renew it automatically; send this at least once
      every 24 hours during a quiet task.
  aethyme broker finish --session <id> [--timeout <1..86400 seconds>] [--keep-worktree] [--abandon --reason <why>] [--json]
      Higher-level lifecycle close: closes only when the session has no
      dirty WIP and no committed work waiting for submit/promotion. Where
      the repository sets [delivery] push_session_branches, also refuses
      while HEAD has commits no remote holds; --abandon --reason closes
      anyway, over unpushed or undelivered work, and records a
      broker.session.abandoned_unpushed event. Work the fetched default
      branch already holds counts as delivered, whatever the pull request's
      merge style. If it
      is not safe, prints the next command; suggests cleanup only when
      cleanup would pass without --force. Git checks share a 60-second
      deadline by default; --timeout changes it, and an expiry names the
      timed-out check with safe status/handoff guidance. Successful closure atomically
      persists a redacted session.finished handoff with delivery, pending
      work, leases, last-gate provenance, and the recommended next action.
  aethyme broker handoff (--session <id> | --worktree <path>) [--json]
      Read the latest persisted session.finished handoff for one session,
      or the newest completed session registered to a worktree. Does not
      refresh sessions, leases, gates, events, or command telemetry.
  aethyme broker report capture --kind <bug|improvement> --title <text> [--session <id>] [--include-task] [--stdout | --output <filename>] [--json]
      Build an allowlist-only diagnostic snapshot entirely offline. By
      default, atomically writes a new JSON artifact beneath
      .aethyme/reports/ and prints its SHA-256 for review. --output accepts
      a filename (or .aethyme/reports/<filename>) without overwriting;
      --stdout emits the exact report bytes and prints the digest to stderr.
      Task text and coordinated-operation reasons are omitted unless
      --include-task is explicit.
  aethyme broker report list [--json]
      List valid captured reports newest-first with capture time, kind,
      Aethyme version, current SHA-256 digest, and filed/unfiled state.
      Invalid local artifacts are reported separately; no state is changed.
  aethyme broker report show <filename> [--json]
      Inspect one captured report by filename or its repository-relative
      .aethyme/reports/<filename> path. Recomputes the current digest and
      refuses symlinks, path escapes, oversized files, and invalid schemas.
  aethyme broker report render <filename> --form <form.yml> [--output <name>.issue.md] [--json]
      Render a captured report through one repository issue form, entirely
      offline. The form must be a .github/ISSUE_TEMPLATE/*.yml file. Known
      allowlisted report fields become Markdown sections in form order;
      unknown fields remain explicit unfilled sections. Exits non-zero after
      rendering when any required field is still unfilled. --output atomically
      creates an editable .aethyme/reports/*.issue.md review artifact.
  aethyme broker report file <path> --repo <owner/name> --confirm <sha256> [--json]
      File an exact reviewed `report render --output` artifact through the
      coordinated GitHub operation layer. Refuses digest drift and unresolved
      required fields. Successful issue URL/number metadata is journaled and
      recorded locally; ambiguous outcomes require explicit reconciliation and
      are never retried automatically.
  aethyme broker quality-report plan <path> --repo <owner/name> --pr <number> [--json]
  aethyme broker quality-report publish <path> --repo <owner/name> --pr <number> --session <id> [--json]
      Validate and idempotently publish a revision-bound, redacted quality
      report as the broker-owned neutral/advisory PR summary. Publication is
      opt-in and uses the coordinated GitHub operation lane; it never changes
      gate selection or CI certification.
  aethyme broker issues apply <manifest.toml> --repo <owner/name> --session <id> --reason <authorization> [--dry-run] [--json]
  aethyme broker issues sub-issue add|remove <parent> <child>... --repo <owner/name> --session <id> --reason <authorization> [--json]
  aethyme broker issues upsert --repo <owner/name> --fingerprint <key> --title <title> --body-file <path> [--label <label>]... [--session <id>] [--json]
  aethyme broker issues upsert --repo <owner/name> --fingerprint <key> --resolve [--body-file <path>] [--session <id>] [--json]
      Keep one issue per automation outcome (#1238). The first failure opens
      an issue carrying a hidden <!-- aethyme-outcome:<key> --> marker; a
      repeat comments on it at most once per issue_comment_interval_minutes;
      --resolve comments and closes it. Opt-in on the default branch:
      [automation] issues = allow, issue_labels and issues_per_day. Denied,
      unlisted-label and over-budget requests write nothing and are recorded
      locally. Writes are journaled before they run; with --session they go
      through the coordinated GitHub operation layer.
  aethyme broker outcomes report --source <kind:name> --failed --title <title> [--body-file <path>] [--key <key>] [--commits <from>..<to>] [--session <id>] [--json]
  aethyme broker outcomes report --source <kind:name> --recovered [--body-file <path>] [--key <key>] [--session <id>] [--json]
      Report an automation's failure or recovery to its [[automation.outcomes]]
      rule on the default branch (#1238). A failure resolves the owners of
      --commits (with notify_owners, narrowed to the rule's paths), keeps one
      issue for outcome:<source>[:<key>] naming every owner's branch and pull
      request, and notes each live owner with a link to it. A recovery
      resolves the issue. Every action is reported with its status; exit 3
      when one was refused or failed, after the report.
  aethyme broker external-events ingest <normalized.json> [--json]
      Ingest one adapter-verified, digest-bound normalized event. The strict
      schema rejects provider payload fields and stores only allowlisted
      repository/PR/commit provenance. No listener or poller is started.
  aethyme broker external-events list [--all] [--json]
      List unresolved events newest-first (or the bounded full history).
  aethyme broker external-events show <id> [--json]
      Inspect one exact redacted event and its resolution state.
  aethyme broker external-events reconcile <id> --outcome <assign|ignore> --reason <text> [--session <id>] [--json]
      Resolve retained ambiguity explicitly. Assignment requires --session;
      unsupported or repository-mismatched events can only be ignored. The
      reason is stored as a SHA-256 digest, never as text.
  aethyme broker start --task <text> [--short-name <name>] [--new] [--base <ref>|--stack-on <session-id>] [--pull-request <number>] [--path <repo-path>]... [--agent <name-and-email>] [--repo-name <name>] [--tab-name <name>] [--ai-provider <provider>] [--json]
      Create a broker-managed worktree + branch and register a session,
      recording every reviewed --path as an optional note of intent (no claim
      is needed to edit), but do not spawn a process.
      Prefer this over adopting the main
      checkout for agent work; it isolates the git index and worktree.
      --agent as in adopt (see above).
      --stack-on builds on another open session's unmerged branch: the new
      branch starts at that session's tip, its draft PR targets that branch,
      `sync` follows it, and when the parent PR merges the broker retargets
      this PR onto the default branch (or the nearest unmerged ancestor).
      When exactly one stale or parked session of this tab, whose holder is
      gone, has the same task, `start` continues it (restoring a parked
      checkout, listing its uncommitted paths) and says so; --new always
      creates a new session. Other matches only print a suggestion.
  aethyme broker start-agent --task <text> --cmd <command> [--short-name <name>] [--pull-request <number>] [--agent <identity>] [--repo-name <name>] [--tab-name <name>] [--ai-provider <provider>] [--json]
      Create a worktree + branch and spawn <command> in it (sh -c),
      logging to .aethyme/logs/.
  aethyme broker prepare status --session <id> [--json]
      Inspect repository-declared dependency preparation for one worktree.
      This is read-only and reports the exact remediation when preparation is
      absent, stale, interrupted, failed, or invalid.
  aethyme broker prepare --session <id> [--offline] [--wait <duration>] [--json]
      Explicitly run the repository's .aethyme/prepare.toml commands in the
      session worktree. Shared caches are serialized host-wide; no command is
      ever run automatically by start or adopt. --offline refuses any step
      without a declared offline_command. A shared cache held by another
      session is waited for (10m by default; --wait 0s fails fast).
  aethyme broker advanced worktree-root [--json]
      Resolve the scanner-safe external root used by future broker starts.
      Read-only: reports the preferred location, repository key and
      fallbacks without creating any directory. A [worktrees] root in
      .aethyme/config.toml supersedes the per-user default while it exists,
      is outside the repository and has worktrees.min_free_bytes free;
      otherwise starts use the default and say why.
  aethyme broker advanced worktree-root binding plan <exact-root> <keyed_container|direct_root> [--json]
      Review an existing legacy root before binding it to this repository.
      Planning does not discover, create or change a root.
  aethyme broker advanced worktree-root binding apply <exact-root> <keyed_container|direct_root> --confirm <sha256> [--json]
      Bind only the reviewed legacy root if every planned identity still matches.
  aethyme broker advanced worktree-root recovery plan [--json]
      Inspect an incomplete fresh-root reservation and its durable prefixes.
  aethyme broker advanced worktree-root recovery apply --confirm <sha256> [--json]
      Complete only the fresh-root reservation bound to the reviewed digest.
  aethyme broker worktrees [--measure] [--json]
      List every worktree on this host with its repository, size, age and
      what removing it would lose (uncommitted, unpushed, recoverable).
      Read-only. Sizes come from recorded measurements, then walks within a
      10 s budget; a row not measured in time reports size unmeasured and the
      totals are floors. --measure walks every checkout instead.
  aethyme broker agents [--json]
      List live sessions with activity-derived liveness, refreshing
      diff-derived leases and warning on overlapping edits.
  aethyme broker owners --commits <from>..<to> [--path <glob>]... [--json]
      Name the sessions that produced the landed commits in a range, narrowed
      to commits touching any --path glob (#1238). Each commit is traced to
      the merge that landed it; its pull request and branch map to sessions,
      finished ones included, each with liveness, branch and pull request.
      A single commit reads as the commits it brought in. Read-only.
  aethyme broker leases [--session <id>] [--json]
      Refresh and list active leases plus current overlaps; --session scopes
      the list and overlap pairs to that session.
  aethyme broker leases claim <path> [<path>...] --session <id> [--ttl <seconds>] [--json]
      Optionally record a note of intent on a path (end it with / for a
      directory claim). Never needed to edit: other sessions' leases never
      block you, and you never need to claim before editing.
  aethyme broker leases plan <paths...> [--session <id>] [--json]
      Read-only inspection of who else is on a path. Reports exact and
      directory overlaps, owner liveness and worktree, expiry and next actions.
      Never a pre-edit step: no result of it stops you editing.
      Does not create or refresh leases.
  aethyme broker leases explain [<paths...>] [--json]
      Each active lease (or those overlapping <paths>) with its liveness:
      active, idle, stale or unknown, bound to the holder process, with the
      evidence. A holder gone past [leases] stale_grace_minutes no longer
      conflicts but is still listed. Read-only.
  aethyme broker leases request-release <path> --session <id> --reason <why> [--json]
      Optional heads-up to every other session holding a lease on <path>.
      The holder sees it in broker status with ack/decline commands and may
      ignore it. The requester keeps working in its own worktree and never
      waits for a reply; a lease never stops anyone editing. A holder gone
      past [leases] stale_grace_minutes is granted against at once; one
      whose liveness is unknown never is. Inspect the holder's task and
      relevant diff first: usually `note send` is the better message.
  aethyme broker leases ack <request-id> --session <holder> [--json]
      Optional reply to a release heads-up: the holder's leases on the path
      are released. Ignoring the request is also fine.
  aethyme broker leases decline <request-id> --session <holder> --reason <why> [--json]
      Optional reply that keeps the leases; declining is never required.
  aethyme broker leases wait <path> --session <id> [--timeout <seconds>] [--json]
      Rarely useful, never needed to edit: explicitly block this command until
      no other session holds <path> (exit 0, released), the
      broker granted it from a stale holder (exit 10), a request was declined
      (exit 11), the requester session closed and cancelled the request while
      the path remains held (exit 13), or --timeout (default 300) ran out (exit 12).
  aethyme broker leases export (--session <id> | --entry <id>) [--limit <n>] [--json]
      Export bounded, redacted lease ownership and deterministic routing
      categories from committed [leases.routing] configuration. Includes
      historical released and expired rows for the selected session. Never
      refreshes leases or writes broker state or command telemetry.
  aethyme broker leases release <path> --session <id> [--json]
      Release an explicit claim.
  aethyme broker ownership [list] [--json]
      List named operations a live session declared it is driving, with each
      holder's liveness and last coordinated operation.
  aethyme broker ownership claim <name> --session <id> --reason <text> [--json]
      Declare this session is driving <name>, e.g. a release.
      Refused only while another session holds it and is working; a quiet
      holder's claim is taken over and the report names it. Finishing the
      session ends the claim.
  aethyme broker ownership release <name> --session <id> [--json]
      Release this session's claim on <name>.
  aethyme broker resources plan <request.json> [--json]
      Read-only host-wide availability estimate for a typed resource bundle.
      Never reserves a port, namespace, capacity slot, or exclusive key.
  aethyme broker resources explain <request.json> [--json]
      Read-only diagnosis joining each blocked resource to its exact lease,
      holder process, liveness, and wait/reconcile guidance.
  aethyme broker resources pressure [--json] [--reclaim-mcp --idle-hours <n> [--apply]]
      Read-only inactive-agent diagnosis, grouped by recorded holder identity.
      RSS sums are observational, shared pages may repeat; swap is unmeasured.
      Unknown evidence stays null. Never reaps resources. Adds `mcp`: MCP server
      processes and their browser children per owning agent and server kind.
      --reclaim-mcp plans, and with --apply performs, SIGTERM then SIGKILL of
      the MCP server trees of agents idle at least --idle-hours (exact PIDs
      re-verified just before each signal; never the agent). Dry run by
      default; an agent may need a restart to regain its servers.
  aethyme broker resources acquire <request.json> [--wait <duration>] [--grant-out <path>] [--json]
      Atomically reserve the full bundle. --wait bounds contention retries.
      --grant-out atomically creates a mode-0600 private grant and keeps the
      ownership token out of command output.
  aethyme broker resources run <request.json> [--wait <duration>] [--cleanup-command <shell>] [--json] -- <command> ...
      Store v2 holds capacity before spawn; fresh opens by older binaries fail.
      Supervised request IDs are one-shot. SQLite fences already-open old
      writers from releasing/reaping held allocations or exceeding the pool
      limit. Any cleanup must succeed, and the child and optional cleanup
      groups must be observed absent; otherwise reconcile the exact
      generation after reviewing cleanup.
  aethyme broker resources artifact-run <path> --session <id> [--wait <duration>] [--cleanup-command <shell>] [--json] -- <command> ...
      Hold a strict cooperative claim on one generated file through command
      and cleanup. Other sessions cannot take it over merely because of idle
      activity. Run from the named session's own worktree root.
  aethyme broker resources renew <grant.json> --ttl <seconds> [--json]
  aethyme broker resources release <grant.json> [--json]
      Renew or release with the exact grant returned by acquire. Tokens are
      read from the file rather than command arguments or broker telemetry.
  aethyme broker resources list [--all] [--json]
      Read-only inventory. Ownership tokens are never included.
  aethyme broker resources reap [--dry-run] [--json]
      Reclaim ordinary capacity from quarantined leases whose holder is gone;
      supervised capacity holds remain until clean release or reconciliation.
      --dry-run projects capacity reconciliation without changing registry rows.
  aethyme broker resources reconcile <lease-id> --confirm <generation> [--json]
      Release an expired, quarantined allocation after reviewing host cleanup.
      The generation confirmation fences stale cleanup commands.
  aethyme broker console [status|list] [--json]
      Show the exact revision of this checkout and list consoles serving this
      repository right now, including each marker's branch, commit, worktree,
      port, and integration relation. Each console also reports whether its
      recorded checkout still exists and whether its supervisor is alive; a
      stale console names the `console stop` command that retires it.
      Read-only; reserves nothing.
  aethyme broker console stop <lease-id> [--force] [--dry-run] [--wait <duration>] [--json]
      Send SIGTERM to a console's supervising `console run`, which stops the
      server's process group, releases the lease, and removes the marker.
      Refuses a console that is not stale without --force, and never
      signals a holder whose lease expired, whose console has no verified
      marker, or whose pid cannot be proven to be the lease's supervisor.
      Waits up to --wait (default 10s) for the lease to be released.
  aethyme broker console plan [--allow-parallel] [--json]
      Show exactly what a console launch would reserve under the current mode
      without reserving it.
  aethyme broker console run [--wait <duration>] [--allow-parallel] [--json] -- <command> ...
      Run a dev server under the repository's console mode. `singular` takes
      one exclusive key and one pinned port, so a second launch anywhere on
      this host is refused with the console that already holds it.
      `--allow-parallel` is an explicit testing escape hatch: it keeps a
      registry lease and allocates another port from the configured range.
      `per_worktree` takes a distinct port, namespace, and one slot from a
      bounded pool, so worktrees run side by side without exhausting the host.
      `unmanaged` reserves nothing and executes directly. Allocations reach
      the command as AETHYME_RESOURCE_PORT, AETHYME_RESOURCE_NAMESPACE, and
      AETHYME_RESOURCE_SLOT. Managed commands also receive
      AETHYME_CONSOLE_MARKER and AETHYME_CONSOLE_MARKER_DIGEST; the marker is
      removed after clean shutdown. Configure with [console] in
      .aethyme/config.toml: mode, port, port_end, pool_limit, ttl_seconds.
  aethyme broker exec --session <id> [--non-interactive] [--timeout <1..86400 seconds>] [--json] -- <command>
      Run a command in the session worktree, then fail if it creates or
      modifies dirty paths outside explicit leases or in adoption-time
      foreign files. Exports AETHYME_TEST_DB_SUFFIX=s<id>-exec and
      AETHYME_SESSION_SCRATCH_DIR (the session's scratch directory).
      Supervised execution has a 1800-second deadline by default; --timeout
      overrides it. On expiry, the supervisor verifies process-group cleanup
      before the ownership audit, and JSON reports command_timed_out as true.
      --non-interactive selects supervised process-group execution even when
      a terminal is available. This is a caller assertion, not TTY isolation:
      stdio routing stays the same as the default, and the child may still open
      the terminal. Use it only for commands that do not need terminal
      interaction; terminal reads or job-control operations may stop or fail.
      Automatic legacy terminal execution has no deadline; an explicit
      --timeout is refused in that mode. Combine it with --non-interactive
      only for a command that does not need terminal interaction.
      If the supervised helper cannot start, the child is not dispatched.
  aethyme broker commit --session <id> [--non-interactive] [--timeout <1..86400 seconds>] [--json] -- <git-commit-args>
      Run a local Git commit for the session's own checked-out branch. It
      refuses inherited Git routing/config overrides, hook-bypass options,
      incomplete path inventories, and paths outside current session ownership.
      The command uses normal Git hooks and records a guarded-exec receipt.
  aethyme broker exec-status --session <id> [--receipt <32-hex-id> | --limit <1..100>] [--json]
      Read guarded-exec outcomes for this repository and session. A starting
      or running receipt is not process-liveness proof; this command never
      signals, cleans up, or changes session state.
  aethyme broker git --session <id> [--repo <owner/name>] [--scope <scope>] [--effect <read|write|destructive>] [--reason <text>] [--destructive [--cross-session <id>]] [--no-wait|--queue-timeout <seconds>] [--json] -- <git-args>
      Run Git through the durable operation coordinator. Remote Git commands
      require an exact --repo. Repository writes are serialized, journaled,
      and fail closed after a crash with an unknown remote outcome.
      A write queues for the repository lock and is recorded while it waits, so
      `operations list` shows it. Use --no-wait to refuse rather than queue, or
      --queue-timeout <seconds> to give up after a bounded wait.
      A destructive write to a branch that belongs to another live session is
      refused unless --cross-session names that session.
  aethyme broker gh --session <id> --repo <owner/name> [--scope <scope>] [--effect <read|write|destructive>] [--reason <text>] [--destructive [--cross-session <id>] [--ref-write-acknowledged]] [--no-wait|--queue-timeout <seconds>] [--json] -- <gh-args>
      Run GitHub CLI through the same repository coordinator. The broker sets
      GH_REPO from the exact target and never persists command output or
      secret-bearing argument values. After a successful `gh pr merge`, it
      refreshes the tracked target and removes a fully landed integration
      layer; mixed or uncertain work remains unchanged with recovery guidance.
      A command that can delete or move a branch ref (pr merge|close
      --delete-branch, update-branch --rebase, repo sync --force, api ref
      writes, GraphQL mutations, aliases) is checked against the exact branch
      it touches; one the broker cannot pin to a branch is refused when a
      shared branch could be involved, even with --destructive
      --ref-write-acknowledged.
  aethyme broker merge-chain --session <id> --repo <owner/name> --reason <text> <pr>... [--merge-method <merge|squash|rebase>] [--poll-seconds <n>] [--checks-timeout <seconds>] [--main-timeout <seconds>] [--gates-workflow <file> [--dispatch-after <seconds>]] [--dry-run] [--json]
      Land pull requests one at a time, in order. For each: mark it ready,
      update it onto the base when behind, wait for the latest run of every
      check on that exact head, merge with --match-head-commit, then wait for
      the base branch's runs on the merge commit (dispatching --gates-workflow
      when none appears). Stops at the first failure and names the safe next
      action; every write is a journaled `gh` operation. Re-running resumes:
      merged pull requests are skipped and the last one is verified again.
  aethyme broker operations list [--limit <n>] [--before <id>] [--session <id>] [--status <status>] [--repo <canonical-id>] [--provider <git|github>] [--json]
      List a filtered newest-first page of the durable operation journal.
      `operations` without `list` is a compatibility alias during deprecation.
  aethyme broker operations show <id|host-operation-id> [--json]
      Show one exact durable operation and its reconciliation state, evidence,
      write barrier, and complete recovery commands when inspection is required.
  aethyme broker operations reconcile --operation <id|host-operation-id> (--outcome <succeeded|failed> | --inspect-remote) --reason <text> [--json]
      Record a broker inspection proposal for an exact-ref Git push, or record
      an operator-asserted outcome. Inspection never clears the write barrier.
  aethyme broker operations stats [--repo <canonical-id>] [--limit <n>] [--json]
      Read bounded lock-hold, queue-wait, queue-depth, and known-unrelated
      contention measurements. Older operations without timing data are
      reported as unmeasured; this command never changes lock policy.
  aethyme broker blockers [--json]
      Read-only: every current blocker across broker.db, the host operation
      and resource ledgers, gate pidfiles, and conflict notices, each with a
      stable id (op:<n>, hostop:<hex>, resource:<id>, lease:<id>,
      gatecache:<gate>@<tree>, pidfile:<session>-<gate>, action:<session>),
      its cause, and the one command that clears it.
  aethyme broker unblock <id> [--outcome <succeeded|failed>] [--reason <text>] [--confirm <generation>] [--json]
      Clear one blocker through its store's recovery path. Outcome-unknown
      operations need --outcome and --reason from an operator who inspected
      the remote; cached failing gate verdicts need --reason; unclosed
      resource leases need --confirm <generation>. Refusals exit 3 and name
      the flag they need.
  aethyme broker advisories list [--all] [--json]
      List outstanding non-blocking advisories newest-first. --all includes
      acknowledged, suppressed, and resolved history. Deliberate inventory
      refreshes bounded maintainer recommendations; the broker database is authoritative.
  aethyme broker advisories show <id> [--json]
      Show one exact advisory with paths, evidence, integration provenance,
      creation time, and resolution state.
  aethyme broker advisories ack <id> [--json]
      Acknowledge one advisory idempotently and atomically refresh
      .aethyme/broker-advisory.md from the remaining outstanding rows.
      Promotion/lease advisories repeat on session commands, after
      post-commit, and before uncached gates whose cost exceeds 1; they
      remain informational and never alter command or promotion outcomes.
  aethyme broker advisories suppress <id> [--json]
      Suppress a maintainer recommendation across later evidence samples.
      Session-facing coordination advisories cannot be suppressed.
  aethyme broker advisories metrics [--json]
      Inspect bounded, content-free shown-to-action correlation. Metrics
      never retain task text, command arguments, paths, evidence, or secrets.
  aethyme broker exposures plan [--json]
      Read-only reconciliation plan against the remote default branch's
      freshly advertised exact SHA. Normal status never performs this check.
  aethyme broker exposures apply --session <id> --confirm <sha256> [--json]
      Rebuild the plan, journal a second exact remote observation, and resolve
      only contained exposures and advisories without live lease overlap.
  aethyme broker main-checkout rescue [--apply [--fetch]] [--json]
      Unstick a primary checkout the sync cannot move, without losing work.
      Without --apply it is a plan: what would be saved (local commits,
      staged, unstaged and untracked files), what would move, and the rescue
      branch name; nothing changes. With --apply it takes the sync's move
      marker, snapshots HEAD, the staged state and every unstaged and
      untracked non-ignored file into one commit on
      rescue/main-checkout-<UTC date>-<head7> using private indexes only,
      verifies the snapshot equals the working tree, writes and verifies
      .git/aethyme-rescue/<name>.bundle, resets the checkout to the
      already-fetched upstream default branch (--fetch fetches it first),
      removes only untracked files the snapshot holds exactly, and records
      the outcome in the main-checkout sync state. Refuses when the checkout
      is not on the default branch, an adopted session is in use on it, a
      merge, rebase, cherry-pick or revert is in progress, or the snapshot
      cannot be verified (exit 3). Never pushes, never deletes ignored files,
      never touches .aethyme/ state; prints how to restore saved work and the
      push command to run yourself.
  aethyme broker main-graph build [--force] [--full] [--json]
  aethyme broker main-graph status [--json]
      The import/test/doc map of the default branch, built from Git objects at
      the fetched tracking ref (never a working tree) and stored once per
      repository in the host cache for every worktree to read. build is what
      the PR-watch tick runs detached: one host build unit with a 5 s wait
      (it skips rather than queues), background priority, at most every ten
      minutes and only when the default branch moved; --force ignores the
      throttle, --full re-reads every file instead of only the files whose
      blobs changed. A failed build keeps the last good map serving. status
      shows the generation, how far behind the default branch it is, and the
      failure backoff. Read it with `aethyme graph related <path>`.
  aethyme broker proof plan [--session <id>] [--base <rev>] [--head <rev>] [--json]
  aethyme broker proof run --session <id> [--base <rev>] [--head <rev>] [--detach] [--dry-run] [--json]
  aethyme broker proof check [--head <rev>] [--json]
  aethyme broker proof status [--session <id>] [--head <rev>] [--json]
  aethyme broker proof stats [--window <N>d] [--lane <breeze|flight|cert>] [--json]
  aethyme broker proof comment --session <id> [--pr <number>] [--json]
  aethyme broker proof project <flight|cert> <start|resume|status|list|repin-semantics> [<name>] [--head <rev>] [--detach] [--json]
      The proof lane ([proof] in .aethyme/config.toml, off by default; an
      unused lane costs one config read). plan maps the session's change onto
      graph units, keeps callables under risk_paths, drops symbols whose head
      bytes already have a proved or refuted ledger row, and admits the rest
      against [proof.budget]; skipped symbols carry their reason. run attempts
      the plan's targets one at a time through the configured adapter in a
      disposable export of head, one ledger row each in
      .aethyme/run/proof-ledger.ndjson of the main checkout; one run per
      repository at a time (a second exits 0 with already_running); --detach
      starts it in the background. check is the gate: it exits 1 only when a
      refutation whose counterexample was replayed natively matches a symbol
      that is byte-identical at head; unknown, stale and unavailable inputs
      never block. status lists the latest outcome per symbol, fresh or
      stale, and today's budget use; stats reports totals and the kill
      verdict (continue, disable or insufficient_data). comment renders the
      session's ledger rows, today's budget use and the kill state as one
      pull request comment, edited in place (hidden marker), through the
      coordinated gh write path; [proof] comment_on_pr posts it after a
      detached run. project is the flight and cert lanes ([proof.flight],
      [proof.cert], each off by default and independent of [proof]):
      long-lived projects, not per-diff runs. Each project keeps its state in
      a persistent workdir, .aethyme/proof-projects/<lane>/<name>/, whose
      source files are refreshed to the integration head (or --head) at each
      session start and whose .code-proof/ is never touched by the refresh.
      start begins a project, resume continues it, each as one bounded
      session through the lane adapter, admitted by the lane's budget
      (sessions per day, tokens per session and per week). resume is refused
      while DECISIONS.md has an open entry: the human answers by editing it.
      The human owns Props/ and pinned/ (and, for cert, statements.txt and
      the *Spec.lean modules): the adapter's sandbox denies writing them and
      the ledger row reports pinned_changed with the changed paths. status
      and list show each project's state (new, running, awaiting_decision,
      idle, reported or unavailable), derived from its files; --detach starts
      a session in the background. stats --lane names the lane it judges.
  aethyme broker note send --session <sender> --to-session <recipient> --message <text> [--json]
  aethyme broker note send --from automation:<name> --to-session <recipient> --message <text> [--fingerprint <key>] [--json]
  aethyme broker note list --session <recipient> [--json]
  aethyme broker note ack --session <recipient> (--id <note-id> | --automation-id <note-id>) [--json]
      Send, inspect, and acknowledge bounded repository-local coordination
      notes between live sessions. Unread notes surface on the recipient's
      next broker command; event payloads never contain message text.
      An automation, which has no session, sends with --from (#1238); with
      --fingerprint a repeat while its last note is unread is not queued
      again. Automation notes surface and acknowledge like session notes.
  aethyme broker gates validate [--json]
      Parse and validate .aethyme/gates.toml.
  aethyme broker gates incidents list [--json]
  aethyme broker gates incidents confirm <failed-run-id> <test-id>... --session <id> [--pr <n>] [--json]
  aethyme broker gates incidents resolve <incident-id> <passing-run-id> [--json]
  aethyme broker gates incidents handoff <incident-id> <expected-owner> --session <new-owner> --reason <text> [--json]
      Record or resolve bounded advisory ownership of a confirmed base failure;
      never skips gates. Confirmation requires exact base/definition/profile evidence.
  aethyme broker gates manifest [--head <ref>] [--json]
      Emit a versioned content-free gate-selection manifest from exact
      committed policy (default head: HEAD). Commands are never included.
  aethyme broker gates scope --base <ref> --head <ref> [--json]
      Evaluate the shared path selector for two exact commits using the
      gates.toml committed at head. Read-only; semantic hints stay advisory.
  aethyme broker gates affected --session <id> [--json] [--timings]
      Show which gates the session's diff selects and why, warning on stderr
      when a phase exceeds its 5-second budget. --json prints the selection
      array; --json --timings prints an object that adds per-phase timings.
  aethyme broker gates semantic --session <id> [--json]
      Advisory semantic gate-selection report: shows enforced path-triggered
      gates plus caller-edge suggestion status. Never changes what submit,
      CI, or gates run execute.
  aethyme broker gates run --session <id> [--only <gate>] [--no-cache] [--json]
      Run affected gates cheap-first with tree-hash caching; cancels this
      session's obsolete in-flight runs; stops at first failure. Text
      abbreviates each proven tree hash; JSON includes the full hash.
      --no-cache executes fresh, then stores the new result normally.
  aethyme broker gates run --all [--only <gate>] [--no-cache] [--json]
      Run EVERY gate in cost order against the current worktree — no
      diff selection, no session. Same runner, streaming, and tree-hash
      result cache as session runs; stops at first failure and exits
      non-zero if any gate does not pass. The CI entrypoint: gates.toml
      is the single definition of verified for CI and broker alike. Text
      abbreviates each proven tree hash; JSON includes the full hash.
      --no-cache executes fresh, then stores the new result normally.
  aethyme broker gates pre-push <remote-name> [<remote-url>] [--no-cache] [--json]
      Opt-in adapter for a repository-owned Git pre-push hook. Reads Git's
      ref-update protocol from stdin, requires one clean current-HEAD tip,
      then runs automatic gates with the same cache and host-resource lifecycle.
      Deletion-only pushes need no content gates. Wire this adapter manually
      when a repository wants full pre-push gates in addition to the managed
      publication guard.
  aethyme broker hooks install [--json]
      Explicitly install the three managed git hooks into the shared
      <git-common-dir>/hooks (all worktrees see them): pre-commit runs
      a fail-closed session/upstream guard on protected branches whenever
      local broker state exists, then the cost<=1 gates whose triggers match
      the staged files. Repositories without local broker state remain a
      no-op for contributors who have not deployed Aethyme. Successful
      gates are silent; a failure replays its complete stdout/stderr,
      reports the diagnosis, preserves its exit code, and blocks the
      commit. Post-commit warns when the new commit touches files another
      live session is editing (informational — never blocks). Pre-push blocks
      direct protected/default-branch publication unless it runs inside a
      coordinated broker operation or carries an explicit journaled
      AETHYME_BROKER_BREAK_GLASS_REASON. Refuses to
      touch a hook file it does not own (no aethyme
      marker); with the marker, only the marker block is replaced. The
      hook shims embed this binary's absolute path.
  aethyme broker hooks uninstall [--json]
      Remove the aethyme marker blocks, deleting a hook file only when
      nothing but the shim remained. User content is preserved.
  aethyme broker hooks status [--json]
      Report installed/absent/foreign per managed hook.
  aethyme broker hooks snippet <pre-commit|post-commit|pre-push> [--json]
      Print a copy-pasteable external-manager fragment generated by the same
      renderer as the managed shim. JSON includes the binary, subcommand, and
      arguments. Unknown hook names are rejected.
      (hooks pre-commit / hooks post-commit / hooks pre-push are internal entry
      points the installed shims call — not for direct use.)
  aethyme broker trust [--repo <path>] [--json]
      Show every gate and prepare command this repository defines, then
      record their exact policy digest as trusted on this machine. Until a
      policy is trusted, submit, gates run, the pre-commit hook and prepare
      refuse (exit 3) before running any repository-defined command; a policy
      change needs trusting again. Requires an interactive terminal on stdin,
      so an agent cannot approve itself. Repositories that already had gate
      history are trusted with their current policy automatically.
      AETHYME_TRUST_NONINTERACTIVE_FOR_TESTS=1 is a test-only escape.
  aethyme broker trust status [--repo <path>] [--json]
      Read-only: the checkout's and integration tip's policy digests, whether
      each is trusted, and the approved digests on record.
  aethyme broker pr check [--target <branch>] [--pr <number>] [--agent <name>] [--dispatch] [--cmd <command>] [--json]
  aethyme broker watch pr start --session <id> --repo <owner/name> --pr <number> [--events <comments,reviews,checks>] [--seconds <15..3600>] [--json]
  aethyme broker watch pr monitoring <activate|deactivate|status> --session <id> [--json]
      Opt this session in to PR monitoring. Off by default: while active, a
      pull request opened through `broker gh` starts a watch automatically, and
      the scheduled poller may deliver its review activity to this session.
  aethyme broker watch pr list [--all] [--json]
  aethyme broker watch pr show|poll|pause|resume|stop --id <watch-id> [--json]
  aethyme broker watch pr tick [--limit <1..100>] [--json]
  aethyme broker watch pr service plan --broker-bin <absolute-router> [--seconds <120..3600>] [--json]
      Read-only macOS service plan. Does not install or activate a scheduler.
  aethyme broker watch pr service install --broker-bin <absolute-router> --confirm <plan-digest> [--seconds <120..3600>] [--json]
  aethyme broker watch pr service activate --confirm <installed-plan-digest> [--json]
  aethyme broker watch pr service deactivate --confirm <installed-plan-digest> [--json]
  aethyme broker watch pr service status [--json]
      macOS only: install exact service files without loading a scheduler.
  aethyme broker watch pr batches --id <watch-id> [--all] [--json]
  aethyme broker watch pr ack --id <batch-id> --outcome <addressed|stale|non-actionable|superseded> --reason <text> [--json]
      Persist a metadata-only PR watch and inspect it with one-shot polling.
      Aethyme records provider ids, authors, states, URLs and timestamps, but
      never comment/review bodies. `tick` performs one bounded foreground
      scheduling pass; the broker never starts a background poller.
  aethyme broker watch repo start --session <id> --repo <owner/name> [--events <opened,ready_for_review,reopened>] [--include-drafts] [--include-existing] [--exclude-authors <login,login>] [--auto-watch] [--seconds <15..3600>] [--json]
  aethyme broker watch repo list [--all] [--json]
  aethyme broker watch repo show|events|pause|resume|stop --id <repo-watch-id> [--json]
      Watch every pull request of a repository: each `watch pr tick` lists its
      open PRs (metadata only) and records one event per PR and kind, opened,
      ready_for_review or reopened, exactly once. PRs already open at start do
      not fire unless --include-existing. --auto-watch also starts one per-PR
      watch for each new PR.
  aethyme broker deliveries subscribe --watch <id> --adapter <name> --target <opaque-id> [--policy <notify|resume|review-and-push>] [--json]
  aethyme broker deliveries subscribe --repo-watch <id> --adapter <name> --target <opaque-id> [--policy <review|notify>] [--json]
      A repository-watch subscription delivers one prompt per event. `review`
      (the default) asks the session to code-review the PR; the prompt comes
      from `[watch.prompts.review] body` in .aethyme/config.toml when set.
  aethyme broker deliveries list [--adapter <name>] [--all] [--json]
  aethyme broker deliveries claim --adapter <name> --worker <id> [--seconds <15..900>] [--json]
  aethyme broker deliveries resolve-tab --session <id> [--tabs-file <path>] [--json]
  aethyme broker deliveries dispatch --adapter chau7 --worker <id> [--tabs-file <path>] [--seconds <15..900>] [--json]
      Claim one delivery and decide what to do with it: send to a resolved tab,
      defer while that tab is mid-turn or absent, or abandon when it cannot be
      identified. Deferred and abandoned outcomes are completed for you; a send
      is left open so the caller completes it after the transport succeeds.
      Resolve which Chau7 tab is running a session, from a `tab_list` snapshot
      on stdin or --tabs-file. The broker never calls Chau7 itself; an adapter
      supplies the snapshot and performs the transport. Ambiguity refuses.
  aethyme broker deliveries complete --id <delivery-id> --worker <id> --generation <n> --outcome <delivered|retry|failed> [--error-code <code>] [--json]
      Provider-neutral durable outbox. Claiming fences concurrent adapters;
      completion requires the exact worker and generation. Prompts contain
      allowlisted PR metadata, never comment or review bodies.
      Inspect the open PR for the current branch targeting <branch>
      (default: production). A thumbs-up marker in the PR body means all
      good and skips activity checks. A looking-eyes marker or no marker
      checks comments, reviews, and status checks; new actionable
      activity prepares a Push2prod prompt. With --dispatch, the broker
      attaches that prompt to an existing matching session when possible
      or spawns a Codex agent command.
  aethyme broker review plan [--base <ref>] [--pr <number>]
      Print the reviews this repository's policy would ask for on the current
      change, who would perform them, and what would go on the pull request.
      Reads git and .aethyme/config.toml, needs no session, and performs
      nothing. Every review table is off by default, so an unconfigured
      repository plans nothing.
  aethyme broker review boundary-check --base <ref> [--head <ref>] [--pr <number> --repo <owner/name>] [--label <name>]... [--worktree-policy] [--report-existing] [--json]
      Measure the change between <ref> and --head (default HEAD) against `[review.boundaries]`
      and exit non-zero when `level = \"error\"` and the change crosses a
      boundary no `allow` set covers, or cannot be measured, or adds an import
      in a `forbid_imports` direction (an import check the main import map
      cannot answer is reported and never fails). --report-existing lists the
      forbidden imports already on the default branch instead; --base then
      defaults to HEAD, only to read the policy. Exempt by a
      `Boundary-Exempt: <reason>` commit trailer, or by a pull request label
      from `exempt_labels` (--label, or read from --pr). The policy is read
      from <ref>, so a change cannot loosen the boundary it is checked
      against; --worktree-policy reads the working tree instead. Needs no
      session or broker store, so a CI job can require it.
  aethyme broker review run --session <id> --repo <owner/name> --pr <number> [--base <ref>] [--tabs-file <path>] [--from-provider] [--head <commit>] [--dry-run]
      Perform one tick of the review router for one pull request: decide as
      `review plan` does but with the spent reviews read from the ledger, the
      in-flight reviews read from a Chau7 tab snapshot, and the pull request
      read with read-only gh. First gives up on any review whose reviewer has
      not reported inside the route's stale_after_minutes, so a dead reviewer
      cannot hold a slot forever. Records each request before it is handed out,
      then performs the GitHub writes through the coordinated lane and prints
      the Chau7 spawns for an adapter to start. --dry-run stops after the plan.
  aethyme broker review tick --session <id> --repo <owner/name> [--limit <count>] [--tabs-file <path>] [--dry-run]
      Run `review run --from-provider` over the open pull requests of one
      repository, oldest first, and print one report for the sweep. This is
      the whole scheduler: the broker starts no background poller, so a
      cron entry, a CI step, or a person runs this bounded pass. A pull
      request that fails is recorded in the report and skipped, never fatal,
      so one broken pull request cannot stop the rest of the sweep.
  aethyme broker review ledger --repo <owner/name> [--pr <number>] [--json]
      Print the review ledger: every review request or provider completion, for
      which heads, through which backend, and how it ended. This is the answer
      to \"why was there no review\" -- read-only, needs no session.
  aethyme broker review state --repo <owner/name> --pr <number> --type <review-type> --state <state> [--head <sha>] [--note <text>] [--completed-for-commit <sha> --verdict <verdict> --reviewer-provider <provider> [--reviewer-model <model>]] [--json]
      Report what became of one requested review: running, satisfied, failed,
      recorded, or abandoned. A satisfied report includes the typed completion
      commit, verdict, and reviewer identity. Without --head, an exact
      completion-head match is used or a new unsolicited provider result is
      recorded. The broker decides and records; whoever performs the review
      closes the row here, which is what drains the router's concurrency slots.
      --head targets a superseded request.
  aethyme broker review waive --repo <owner/name> --pr <number> --type <review-type> --head <sha> --reason <text> [--agent <name-and-email>] [--json]
      Excuse one review dimension at one head, on the record. Waives exactly
      the named type at the named commit and nothing else: a new head has no
      waiver, so it expires without anyone withdrawing it. --reason is stored
      as text, not as a digest, because it is addressed to whoever later asks
      why this dimension is green. Never use `review state --state satisfied`
      for this -- that claims a review ran.
  aethyme broker review register --session <id> --repo <owner/name> --pr <number> [--json]
      Opt an exact live session and open draft PR into the configured review
      lifecycle after verifying repository, base, and full head SHA evidence.
  aethyme broker review show --session <id> [--json]
      Read the exact persisted review state and next action without provider I/O.
  aethyme broker review request --session <id> [--json]
      After a successful broker submission, revalidate GitHub evidence and
      coordinate the idempotent ready-for-review write.
  aethyme broker review unlock --session <id> [--json]
      Poll and revalidate configured review/head/base/open evidence, then
      and run the configured validation-unlock adapter exactly once.
  aethyme broker review reassign --session <closed-id> --to-session <live-id> --reason <text> [--json]
      Move an active lifecycle from its closed owner to a live session whose
      HEAD exactly matches the lifecycle commit. State and evidence remain intact;
      only a SHA-256 digest of the reason is retained.
  aethyme broker review abandon --session <id> --reason <text> [--json]
      Explicitly retire a stuck lifecycle without deleting its audit history,
      freeing the PR for fresh registration. Only the reason digest is stored.
  aethyme broker advanced review-thread reply <thread-id> --session <id> --repo <owner/name> --pr <number> --message <text> --reason <text> [--no-wait|--queue-timeout <seconds>] [--json]
      Reply to one inline review thread through a narrowly allowlisted GraphQL
      mutation after verifying its repository and pull request. The broker
      serializes writes for that thread and redacts the reply body from its journal.
  aethyme broker advanced review-thread resolve <thread-id> --session <id> --repo <owner/name> --pr <number> --reason <text> [--no-wait|--queue-timeout <seconds>] [--json]
      Verify and resolve one inline review thread through the same coordinated lane.
  aethyme broker submit --session <id> [--no-cache] [--verify-only] [--json]
      Submit the session's head commit: simulate the merge onto the
      fetched default branch (the local integration branch when there is
      none) and run affected gates on the merged tree. Nothing is promoted:
      the work lands through the session's pull request, and --verify-only
      is accepted for compatibility. Conflicts reject
      before any gate runs and write instructions to
      <worktree>/.aethyme/broker-action-required.md. V1 submits the
      whole session head only; --path/--commit scoping is intentionally
      out of scope while worktree identity is the coordination unit.
      Executed and cached gate results identify the proven tree hash.
      --no-cache bypasses merged-tree cache lookup for this submission,
      but stores each fresh result for later normal reuse.
      Session holder: a session is held by the agent process (claude,
      codex, or AETHYME_AGENT_PID) that started or adopted it. submit,
      advance, push, sync, finish, close, git, gh and adopt --reuse refuse
      another live agent; --take-over moves the session to the caller and
      records a session.holder_bound event. Unidentified callers are not refused.
  aethyme broker submit queued <coordinator-id> --session <id> [--no-cache] [--json]
      Opt into whole-group verification with published sessions already waiting
      for a verification slot and naming the same coordinator. Start ordinary
      verification immediately when a slot is free. A group verdict applies
      only to the combined candidate and authorizes no ref or provider writes.
  aethyme broker submit preverify <head> <base> --session <id> [--json]
      Warm reusable gates on the pinned candidate. A regular submit still verifies it.
  aethyme broker submit batch <base> <session=head>... --session <id> [--no-cache] [--json]
      Verify one candidate from two to sixteen ready published sessions on the exact
      fetched base. Reports the candidate and gates without updating any ref.
  aethyme broker advance [--session <id>] [--pr] [--preverify] [--take-over] [--json]
      Prepare the current worktree when authorized, check its state and
      publish its committed head under the session push policy. --pr also
      requests a pull request under repository policy. Use --take-over for
      an explicit handoff from a live holder. Prints the next safe action.
      Ambiguous writes stop for inspection and reconciliation. --preverify
      starts bounded early verification of an exact published candidate.
  aethyme broker push --session <id> [--pr] [--plan] [--json]
      Publish this session's own agent/* branch to the default branch's
      remote, and nothing else. Commit, then push, as often as you like:
      work that exists only in a worktree is lost with it. A branch that only
      moves forward is pushed plainly; a rebased one is replaced only with a
      lease on the oid this broker last pushed for the session. Requires
      `[delivery] push_session_branches = true` in .aethyme/config.toml on
      the default branch. --pr opens a new pull request using the trusted
      default branch's `[broker.pr] open_as = \"draft\" | \"ready\"` setting
      (default: draft); an existing pull request is reported unchanged.
      --plan pushes nothing: it reads the remote branch once and prints the
      remote, destination ref, proposed oid, the remote oid as this broker
      last knew it and as observed now, and the mode (fast-forward, lease,
      or would refuse, and why). The report of a push names the remote oid
      observed under the push lock and the refs it pushed.
  aethyme broker push --train [--json]
      Alias for `aethyme broker train`.
  aethyme broker sync [--session <id> | --all] [--unstack] [--json]
      Bring this session up to the freshly fetched default branch when it
      is safe: the tree must be clean and nothing in progress. An unpushed
      branch is rebased; a published one has the default branch merged in,
      so a pull request's history is never rewritten. If catching up would
      conflict, nothing changes and the conflicting paths are listed. Only
      the local session branch moves; nothing is pushed, so follow a sync
      with `broker push`. Run it before resuming a reused session and
      when `push` reports related or unknown impact. Graph-disjoint impact permits
      deferring intermediate sync; validate the current merge candidate before merge.
      A stacked session (start --stack-on) syncs with its parent branch until
      the parent PR merges, then with the branch its PR was retargeted to.
      --unstack moves a stacked session and its PR onto the default branch,
      keeping the parent's commits: the choice when the parent PR closed
      unmerged or its session was abandoned.
  aethyme broker repair --session <id> [--json]
      Conflict-scoped recovery: apply the documented local rebase path for
      the latest submit conflict, or rebase onto integration work when
      status reports that conflict surface. Checkpoint divergence is
      handled by `broker checkpoint plan`, never by an implicit broad rebase.
      Then refresh leases and show affected gates. Never submits; run
      submit when the report is clean.
  aethyme broker checkpoint plan --session <id> [--json]
      Read-only recovery plan for a session whose accepted checkpoint is no
      longer an ancestor of its rewritten branch. Reports the old and proposed
      checkpoints, integration relation, pending commit provenance, safety
      refusals, preservation branch, and review digest.
  aethyme broker checkpoint apply --session <id> --confirm <sha256> [--json]
      Rebuild and confirm the exact recovery plan, create the preservation ref
      first, then atomically re-anchor the broker checkpoint. Never rewrites the
      session worktree or hides uncommitted work.
  aethyme broker queue [--active] [--json]
      `--active` lists only entries that can still change (submitted,
      simulating, verified, conflict) — the cheap way to watch a submit in
      flight without paying for the whole inventory on every poll.
  aethyme broker queue history [--limit <n>] [--before <id>] [--json]
      The bare command remains the compatibility inventory. `history` is a
      bounded newest-first terminal page with a stable next_before_id cursor.
      Show the merge queue.
  aethyme broker integration reconcile --upstream <ref> [--resolution-file <path>] [--write-resolution-template <path>] [--dry-run|--apply --confirm <sha256>] [--json]
      Compare already-fetched upstream with local main and promoted queue
      state. Dry-run is the default. --apply marks externally landed work,
      replays reviewed pending work, and rebuilds integration only when
      --confirm matches the dry-run plan digest. A resolution file binds
      queue attestations and per-SHA unrecorded-commit dispositions. The
      template option atomically writes a no-clobber schema-v2 document with
      exact identifiers and deliberately invalid null operator judgments.
  aethyme broker status [--compact] [--session <id>] [--json [--since-revision <token>]]
  aethyme broker status --session <id> --session-view --json [--since-revision <token>]
  aethyme broker status --full [--refresh] [--json]
  aethyme broker status --summary [--json]
  aethyme broker status --refresh [--json]
      Compact by default. In a registered worktree, report the current
      session, its next safe action, and recorded overlaps on its paths or
      declared scopes. --session <id> selects a session from another checkout.
      Elsewhere, summarize repository observations by count and category.
      --compact selects the same default. --json identifies the schema and
      sets form to compact. --session-view is accepted with --session and
      --json as an explicit session view.
      --full covers the whole repository. Omit --session for this form.
      For one session use aethyme broker status --session <id> --json.
      For its lease paths use aethyme broker advanced leases --session <id> --json.
      Advice evidence over 8 KiB is truncated with a drilldown command.
      --summary --json retains its previous brief shape.
      --since-revision returns changed sections of compact JSON; invalid or
      differently scoped revisions return a fresh snapshot. Deferred checks
      remain unknown even when no sections changed.
      --refresh explicitly performs the expensive full lease, conflict and
      cleanup audit and prints the full form; use it when needed.
  aethyme broker events [--session <id>] [--since <id>] [--kind <prefix>] [--follow] [--json]
      Show the append-only event log (see docs/events-contract.md).
      --session selects events owned by that session, not global or peer events.
      --kind filters by prefix (e.g. merge. or lease.overlap); --follow
      waits for database file notifications and retries transient read errors.
  aethyme broker events prune --keep-days <n> [--json]
      Retention: delete events older than <n> days. Event ids stay
      strictly increasing, so existing --since cursors remain valid.
  aethyme broker metrics [--window <duration> | --scorecard <json>] [--format json|table] [--json]
      Cost/benefit accounting from safe local telemetry: broker command
      latency, gate executions vs cache hits, and VCS train, rebase, conflict,
      throughput, and starvation metrics from SQLite audit events.
  aethyme broker train [--json]
      Assemble the next Verified JJ session batch, run candidate gates, publish
      one agent/<train-id> branch, and open a draft PR with its audit payload.
  aethyme broker doctor [--fix-version] [--json]
      Health checks: database integrity, sessions whose worktree is
      gone, orphaned gate pidfiles, and stale local product binaries when run
      inside the Aethyme source checkout. --fix-version is explicit and
      source-checkout-only: when the running CLI is behind integration, install
      and verify both aethyme and aethyme-engine-cli from that exact revision.
  aethyme broker doctor plan [--json]
      Every debris item across stores, with its owner and whether that owner
      is gone, live or unknown: blockers (outcome_unknown operations,
      quarantined leases, ...), stale session worktrees, and the containers
      and volumes gate commands labelled from AETHYME_GATE_LABELS. Read-only;
      prints the digest `doctor apply` needs. A store it could not read is
      listed, never treated as clean.
  aethyme broker doctor apply --confirm <sha256> [--json]
      Remove the labelled containers and volumes a reviewed plan marked
      removable: only those whose gate run is verifiably over, judged again
      now. A plan that changed since review removes nothing. Blockers and
      worktrees are never removed here; their own commands are listed.
  aethyme broker quick-test [--chau7] [--with-gate] [--json]
      Disposable first-run smoke: creates a temporary git repo, runs init,
      adopt, commit, submit, checks it verifies, and removes the repo.
      --chau7 requires a Chau7 runtime marker; outside Chau7 it reports
      that this test is designed to run in Chau7 and skips the smoke.
      --with-gate installs a passing fixture gate and then proves a
      failing variant is rejected.
  aethyme broker verify-loop [--json]   (alias: e2e)
      End-to-end broker verification for operators: snapshot integration,
      run quick-test, run doctor, run broker source tests when this is an
      Aethyme source checkout, then fail if integration moved during the
      run so the result cannot be mistaken for current-tip proof.
  aethyme broker cleanup <session-id> [--force] [--json]
  aethyme broker cleanup --all-cleaned [--closed-before-ms <UTC-ms> --limit <1-1000> [--after-session <id>]] [--apply --confirm <sha256>] [--json]
      Remove one session worktree, or inventory all retained broker-owned
      worktrees from already-closed sessions. Bulk cleanup is a read-only plan
      by default; --apply revalidates and removes only clean worktrees whose
      session work is represented on main, integration, or configured upstream.
      Adopted worktrees are never included in the bulk sweep.
  aethyme broker cleanup resolve <session-id>... --archive [--batch] [--retire] [--allow-adopted] [--archive-ignored-directories] [--confirm <sha256>] [--json]
      Preserve, then remove, a closed session's worktree that cleanup refuses
      because it is dirty, holds pending commits, or cannot be proved landed.
      Without --confirm it prints what would be archived and a digest. With it,
      it writes a recovery archive under the host state directory (a bundle of
      commits no delivery target holds, staged and unstaged patches, untracked
      files Git does not ignore, a manifest and restore steps), reads every part
      back, and only then removes the worktree. A verification failure leaves
      the worktree in place. Discarding stays `cleanup <session-id> --force`.
  aethyme broker cleanup audit [--repo <path>] [--detail] [--json]
      Read-only, repository-scoped audit of every retained worktree, branch,
      Git worktree registration and unowned worktree-root directory. Judges
      committed work against a named snapshot of the default branch, preferring
      the fetched upstream over a stale local branch, and recognises
      fast-forward, merge, squash and rebased delivery. Reports tracked and
      untracked changes separately, a disposition (in_target, integration_only,
      remote_branch_only, worktree_only, dirty, live, missing_checkout_metadata, unknown_provenance),
      bytes, blocker and next action per item, and the cleanup apply digest,
      which binds the same target snapshot. --repo audits the repository at
      <path> instead of the current directory.
  aethyme broker cleanup jj-workspaces [--repo <path>] [--json]
      Read-only: list the JJ workspaces the background cleanup would forget
      because their directory is gone (not `default`, volume mounted, no
      open or closed session recording the path), with kept counts by reason.
      `[cleanup] forget_orphan_jj_workspaces` (default true) turns the lane
      off with false or 0, or sets its per-pass cap.
  aethyme broker representation scan --session <id> [--json]
  aethyme broker representation status --session <id> [--json]
      Read-only: decide whether this session's work is already present on the
      default branch, by comparing its content against each commit the branch
      gained since the session branched. Ancestry is never consulted, so a
      provider-side squash under a new SHA is still found.
  aethyme broker representation record --session <id> --confirm <sha256> [--json]
      Record the reviewed landing so the session can finish. Re-proves the scan
      and refuses if anything moved since it was reviewed.
  aethyme broker reclaim plan [--session <id>] [--full-scan] [--json]
  aethyme broker reclaim apply --confirm <sha256> [--session <id>] [--json]
      Report regenerable build output (target, node_modules, .venv, build,
      dist) in session worktrees, and remove only what was reviewed. An active
      session's artefacts are listed but never removed. Apply removes each
      reviewed path that is still reclaimable and leaves anything new for a
      later plan. --session scopes both to one session's worktree. Without it,
      plan stops finding candidates after 60s (a partial plan cannot be
      applied) and sizing after 20s (the rest are listed unmeasured), and
      reuses sizes another plan measured in the last 90s; --full-scan lifts
      both budgets. Nothing here is recreated for you: a reclaimed worktree
      pays a cold build next time.
  aethyme broker gc plan [--include-active-gate-cache] [--exclude-orphans] [--full-scan] [--json]
  aethyme broker gc plan --service-directory <directory> --request-key <key> --deadline-ms <utc-ms> [--include-active-gate-cache] [--full-scan] [--json]
      The explicit service form verifies this repository's owner, submits or
      joins durable planning and prints the same plan. All three service
      options are required together. No service startup or local fallback;
      retain the key and exact future deadline (at most 30 minutes) for retry.
      Report exact retention-eligible rows, runtime files, represented
      worktrees/refs, finished sessions' build caches, this repository's gate
      cache, estimated bytes, blockers, and (when complete) a stable plan digest. The newest
      gate cache of each kind is kept (active) unless
      --include-active-gate-cache is given; the next gate then rebuilds it
      from scratch. The default plan has a cooperative 10-second shared
      inspection budget;
      an incomplete plan has no apply digest. A nonempty recovery archive
      inventory is deferred by default because verifying its bundles can be
      expensive. --full-scan removes the default 10-second time budget and
      artifact-discovery entry cap; discovery still stops at six directory
      levels. --exclude-orphans omits orphan roots entirely, allowing other
      cleanup when root ownership cannot be established.
  aethyme broker gc apply --confirm <sha256> [--include-active-gate-cache] [--exclude-orphans] [--full-scan] [--json]
      Apply or resume the exact reviewed plan under an exclusive lock. A
      recovery journal makes interrupted row, file, and worktree cleanup safe.
      Pass the same --include-active-gate-cache and --full-scan options used
      for the plan. An existing journal resumes without a fresh plan scan.
  aethyme broker gc abandon --confirm <pending-digest> [--json]
      Archive a pending journal (schema 2, 3 or 4) without resuming or
      removing retained data. Requires a fresh plan review before later apply.
  aethyme broker gc forget-abandoned --confirm <archived-plan-digest> [--json]
      Forget the matching archive or its private interrupted staging files;
      retained project data is not removed. Archives are bounded to 32 files
      and 64 MiB total.
  aethyme broker gc artifact-use reconcile plan <exact-session-id> [--json]
      Review exact marker bytes, closed checkout aliases, registry identity
      history and PID/start/group absence for one retained checkout.
  aethyme broker gc artifact-use reconcile apply <exact-session-id> --confirm <sha256> [--json]
      Remove only markers re-proven quiescent against the exact plan digest.
      Uncertain processes and unmatched historical identities remain blocked;
      stopped applies report removed, retained and unknown markers; this never
      removes the checkout or its broker records.
  aethyme broker gc artifact-use reconcile-all [--apply] [--json]
      Reconcile the whole artifact-use directory of this repository with
      reality: markers and lock files left by retired or removed checkouts and
      killed producers. A plan by default; --apply removes. A key whose lock is
      held is skipped. A checkout is gone only when its path is missing and its
      volume is proven present; a missing or unmounted volume keeps
      everything. A marker is removed only when its checkout is gone or
      replaced and its producer is proven gone (an unknown or unprovable
      producer keeps it), or its checkout is live and its producer is proven
      exited, or it is a pre-dispatch marker older than the park idle window
      whose checkout no process uses and whose session is idle. A key's lock
      files are removed when nothing is left in its marker directory and its
      checkout is gone with no open session recording it, or when no marker
      and no session names the key and it has not changed for the park idle
      window; the second case can remove the empty layout of a checkout that
      still exists, which its next use initializes again. The GC worker runs
      the same pass hourly, at most 2,000 file removals per run, resuming
      where the last run stopped.
  aethyme broker gc sweep [--json]
      Run the unattended build-artifact sweep now with its full budget
      (scaled up when disk is below the gate headroom), ignoring its daily
      cadence. It removes only git-ignored build caches of closed sessions;
      broker open spends at most 250 ms on the same sweep. Open-session caches
      require the reviewed gc reclaim path. Run again to continue a pass that
      paused at its budget. With `[remote_branches] delete_merged = true` it
      also deletes a bounded batch of merged, cleaned session branches from
      the remote, and re-reads the parent PR of every open stacked session.
  aethyme broker gc remote-branches plan [--limit <n>] [--json]
      Preview, writing nothing, which remote session branches the cleanup
      would delete and which it keeps, by reason. A branch is deleted only
      when its PR merged at exactly the remote tip, every session on it is
      cleaned, no open PR uses it as head and none is stacked on it; open
      PRs based on it are retargeted first, and the delete is leased on the
      merged head. --limit bounds the candidates read (default 25, max 200).
  aethyme broker gc trash drain [--max-minutes <n>] [--json]
      Drain this repository's checkout trash now, in the foreground, with
      the lane the background worker runs: the single host-wide deleter,
      paced, re-reading host pressure every 2 s and stopping at once at
      critical memory pressure, in 30-second slices of 3 deleter threads,
      until no entry is left to delete or --max-minutes (default 20, at
      most 60) pass. Refused while another catch-up lane runs on this host.
      Prints the entries removed, files per second and what remains.
  aethyme broker gc service plan [--json]
      Read-only macOS per-repository service plan for fixed `gc sweep --json`
      ticks every 900 seconds. Binds the immutable managed router/engine pair.
  aethyme broker gc service install --confirm <plan-sha256> [--json]
      Install exact service files without loading launchd.
  aethyme broker gc service status [--json]
      Observe service scheduler state and the bounded last-pass, last-error
      and last-refresh receipts. A service whose runtime is gone or no longer
      the installation's current one is refreshed by itself when this command
      runs from that current runtime and the unit and plan verify for this
      repository; `broker status` starts that in the background.
  aethyme broker gc service refresh [--json]
      Rebind the service to the running managed runtime: archive the old
      plan and unit, publish new ones, and reload only if launchd confirmed
      the label loaded; an unknown answer changes nothing. Updates and
      installs do this for services bound to any bundle but the new one.
  aethyme broker gc service activate --confirm <installed-plan-sha256> [--json]
  aethyme broker gc service deactivate --confirm <installed-plan-sha256> [--json]
      Load or unload the exact per-repository service. A changed runtime
      requires a reviewed plan and service generation refresh.
  aethyme broker gc service uninstall --confirm <installed-plan-sha256> [--json]
      Remove exact installed service files only after successful deactivation.
  aethyme broker storage [--json]
  aethyme broker storage plan [--json]
  aethyme broker storage apply --confirm <sha256> [--json]
      Inventory every host worktree root by reconciling disk directories,
      Git registrations, and repository session ledgers. Apply removes only
      exact reviewed orphan roots or stray directories.
  aethyme broker storage identity plan <host-operation-db> <exact-root> [--json]
  aethyme broker storage identity apply <host-operation-db> <exact-root> --confirm <old-sha256:new-sha256:owner-marker-sha256> [--json]
      Review then recover one legacy worktree-root identity after a mount
      identity change. The live root and repository origin must retain their
      inodes, owner marker, repository binding, and nonzero volume UUIDs; the
      confirmation binds the exact old and replacement payloads and owner
      marker bytes. This does not prove historical volume UUIDs.
  aethyme broker storage maintenance-lock plan [--json]
  aethyme broker storage maintenance-lock apply --confirm <sha256> [--json]
      Review or remove only the exact empty, owned maintenance lock proven to
      predate this OS boot. Apply records a durable intent before unlinking;
      refusals retain the lock, and an existing intent requires operator review.
  aethyme broker storage attribute [--apply] [--json]
      List host worktree roots with no ownership marker and whether this
      repository can prove it owns each one: every Git worktree under it is
      registered here, or its name is this repository's key. --apply writes
      the marker for those it can prove, removing nothing; review a new
      storage plan afterwards. A root it cannot prove is never marked.
  aethyme broker check-contract [--base <ref>] [--pr-body <file>]
                                [--commit-messages] [--merged-pr] [--committed]
      Cross-process contract gate: refuse a diff that removes symbols
      listed in the consumers registry unless the PR body, the commits in
      <base>..HEAD, or (--merged-pr, via gh) the pull request GitHub
      associates with HEAD declare a contract decision. Run by CI and by
      the `cross-process-contract` gate. --committed compares base to HEAD
      instead of the working tree. Exit 1 = undeclared contract
      change; the refusal lists every source it read.

Overlaps with another session's explicit lease warn.
";

pub fn run(args: &[String]) -> u8 {
    run_with_mode(args, CompatibilityMode::Normal)
}

/// How the router permits this broker invocation to observe broker state.
/// Degraded repository compatibility uses `ReadOnlySnapshot`; ordinary
/// current-repository operation retains reconciliation behavior.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompatibilityMode {
    Normal,
    /// Carries the router's explanation so a refusal can say why the command
    /// is read-only and what to run next, not merely that it is.
    ReadOnlySnapshot(ReadOnlyCompatibility),
}

/// Why the router chose a read-only snapshot for this repository, and the
/// action that restores normal (writing) broker commands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadOnlyCompatibility {
    /// The repository's compatibility state relative to this binary, e.g.
    /// "repository deployment schema 0 requires an embedded upgrade to schema 1".
    pub cause: String,
    /// The command that returns the repository to normal operation.
    pub remediation: Option<String>,
}

/// The one wording for a flag or command refused because it would write
/// broker state while the router only allows a read-only snapshot. It names
/// the cause, the action that lifts the restriction, and the read-only
/// alternative that works now.
fn read_only_refusal(parsed: &Parsed, refused: &str, snapshot_alternative: &str) -> UsageError {
    let mut message = format!(
        "{refused} writes broker state, so it is unavailable while this repository runs broker \
         diagnostics as a read-only compatibility snapshot"
    );
    if let Some(compatibility) = &parsed.read_only_compatibility {
        message.push_str(&format!(": {}", compatibility.cause));
        if let Some(remediation) = &compatibility.remediation {
            message.push_str(&format!(".\nTo restore it: {remediation}"));
        }
    }
    message.push_str(&format!(
        ".\nFor the recorded snapshot now: {snapshot_alternative}"
    ));
    UsageError::Message(message)
}

pub fn run_with_mode(args: &[String], mode: CompatibilityMode) -> u8 {
    let before = crate::cli_output::snapshot();
    let code = run_with_mode_inner(args, mode);
    crate::cli_output::exit_code_after_output(before, code)
}

fn run_with_mode_inner(args: &[String], mode: CompatibilityMode) -> u8 {
    let resolved = resolve(args);
    if let Some(refusal) = &resolved.refusal {
        return report_dispatch_error(args, crate::exit_status::USAGE, refusal);
    }
    // Help is answered before anything opens the broker or records a metric:
    // asking what a command does must never do any of it (Phase 4, P4.3).
    if wants_help(args) {
        return match help_text(args) {
            Some(text) => {
                out!("{}", text.trim_end());
                0
            }
            None => report_dispatch_error(
                args,
                crate::exit_status::USAGE,
                &format!(
                    "unknown broker subcommand {:?} — see aethyme broker --help",
                    args.iter()
                        .find(|arg| !arg.starts_with('-'))
                        .map(String::as_str)
                        .unwrap_or_default()
                ),
            ),
        };
    }
    if resolved.args.is_empty() {
        let text = if args.is_empty() {
            surface::public_help()
        } else {
            surface::advanced_help()
        };
        eprint!("{text}");
        return crate::exit_status::USAGE;
    }
    run_resolved_with_mode(&resolved.args, mode)
}

/// Dispatch an internal command produced by `resolve`, for trusted in-process
/// callers that have already applied the public-surface checks.
pub fn run_resolved(args: &[String]) -> u8 {
    run_resolved_with_mode(args, CompatibilityMode::Normal)
}

/// Share setup reads across the router preflight and routine status dispatch.
/// Only ordinary compact/summary observation is eligible; audits and mutations
/// retain fresh reads and their established initialization paths.
pub fn with_status_read_context<T>(args: &[String], operation: impl FnOnce() -> T) -> T {
    let args = if args.first().map(String::as_str) == Some("broker") {
        &args[1..]
    } else {
        args
    };
    if routine_status(args) {
        crate::status_reads::with_context(operation)
    } else {
        operation()
    }
}

fn routine_status(args: &[String]) -> bool {
    args.first().map(String::as_str) == Some("status") && {
        let mut index = 1;
        let mut valid = true;
        while index < args.len() {
            if args[index] == "--session" {
                index += 1;
                valid &= args.get(index).is_some_and(|id| id.parse::<i64>().is_ok());
            } else if args[index] == "--since-revision" {
                index += 1;
                valid &= args.get(index).is_some();
            } else {
                valid &= matches!(
                    args[index].as_str(),
                    "--json" | "--json-output" | "--summary" | "--compact"
                );
            }
            index += 1;
        }
        // Compact is the default form, text and JSON alike; only `--full`
        // and `--refresh` (refused above as unknown here) leave the
        // routine path.
        valid
    }
}

/// Dispatch an internal command with the router-selected compatibility mode.
pub fn run_resolved_with_mode(args: &[String], mode: CompatibilityMode) -> u8 {
    with_status_read_context(args, || run_with_status_context(args, mode))
}

fn run_with_status_context(args: &[String], mode: CompatibilityMode) -> u8 {
    let before = crate::cli_output::snapshot();
    let code = run_resolved_with_mode_inner(args, mode);
    crate::cli_output::exit_code_after_output(before, code)
}

fn run_resolved_with_mode_inner(args: &[String], mode: CompatibilityMode) -> u8 {
    // Top-level aethyme init --help and aethyme certify --help use the
    // internal spelling because those are canonical top-level commands.
    if wants_help(args) {
        return match surface::help_text_for_internal_command(args) {
            Some(text) => {
                out!("{}", text.trim_end());
                0
            }
            None => report_dispatch_error(
                args,
                crate::exit_status::USAGE,
                "unknown internal broker command",
            ),
        };
    }
    if args.is_empty() {
        eprint!("{}", surface::public_help());
        return crate::exit_status::USAGE;
    }
    // Someone waits on this command: stale sessions it finds due are left to
    // the shared detached worker (see `ForegroundCommand`).
    let _foreground_command = crate::file_lock::ForegroundCommand::enter();
    let started = std::time::Instant::now();
    let command_output = crate::cli_output::snapshot();
    let spans = crate::phase_telemetry::Recorder::default();
    let _recording = crate::phase_telemetry::install(spans.clone());
    // Before anything touches a disk: launchd starts the scheduled GC tick
    // throttled, and the storage check and broker open below then wait on a
    // busy volume for tens of minutes. Only that tick is raised.
    let sweep_priority = crate::phase_telemetry::span("command_setup_sweep_priority");
    crate::gc::raise_scheduled_sweep_priority(args);
    drop(sweep_priority);
    // Names this process in broker-database write-lock holder records.
    let process_label = crate::phase_telemetry::span("command_setup_process_label");
    crate::db_busy::set_process_command(safe_command_surface(args));
    drop(process_label);
    // The opt-in host service has its own bounded parser and never opens a
    // repository, runs startup maintenance or fast-forwards a checkout.
    if args.first().map(String::as_str) == Some("service") {
        return service::run_service(&args[1..]);
    }
    let internal_hook = args.first().map(String::as_str) == Some("hooks")
        && matches!(
            args.get(1).map(String::as_str),
            Some("pre-commit" | "post-commit")
        );
    // A command killed by SIGINT, SIGTERM or SIGHUP still writes its metric
    // row, naming the span it was in, before dying of the signal.
    let interrupted_scope = {
        let _setup = crate::phase_telemetry::span("command_setup_interruption_monitor");
        (mode == CompatibilityMode::Normal && !internal_hook)
            .then(|| interrupted::enter(args, started, &spans))
            .flatten()
    };
    interrupted::test_hold();
    // O(1) storage check: a statvfs per root and a read of the ledger
    // summary. Starts the storage worker when a budget or floor is breached;
    // a command that needs space reclaims regenerable data first and refuses
    // only if the volume is still below its floor.
    let storage_check = crate::phase_telemetry::span("command_start_storage_check");
    let storage_refusal = crate::storage_ledger::check::command_start(args);
    drop(storage_check);
    if let Some(code) = storage_refusal {
        return code;
    }
    if command_can_discard_work(args) {
        crate::git::require_fresh_git_probe();
    }
    // Dispatched before the shared parser: the contract check is a CI/gate
    // entry point with its own flags (`--base`, `--pr-body`) and its own
    // exit-code contract (2 = bad invocation), and it deliberately records
    // no command metric — it runs on every submit and would swamp the
    // ledger with noise.
    if args.first().map(String::as_str) == Some("check-contract") {
        return crate::contract_check::run(&args[1..]);
    }
    // The recorder is installed above, so the attempt's phases reach this
    // command's metric line.
    maybe_fast_forward_main_checkout(args, &mode);
    // Only a refusal of this command may attach its structured action.
    crate::session_auto_close::clear_refusal_action();
    telemetry::clear_outcome_reason();
    let (code, record_outcome, error) = match run_inner(args, &mode) {
        Ok(()) => (0, true, None),
        Err(UsageError::Help) => {
            eprint!("{}", surface::public_help());
            (crate::exit_status::USAGE, false, None)
        }
        Err(UsageError::Message(message)) => {
            let code = report_command_error(
                args,
                crate::exit_status::FAILED,
                &message,
                crate::cli_output::output_attempted_since(command_output),
            );
            (code, true, Some(message))
        }
        Err(UsageError::Exit { message, code }) => {
            let code = report_command_error(
                args,
                code,
                &message,
                crate::cli_output::output_attempted_since(command_output),
            );
            (code, true, Some(message))
        }
        Err(UsageError::SilentExit(code)) => (code, true, None),
    };
    let code = {
        let _span = crate::phase_telemetry::span("command_output_exit_code");
        crate::cli_output::exit_code_after_output(command_output, code)
    };
    // The verdict is out. Repository knowledge may add context, never change it.
    crate::agent_hook::knowledge::settle(!crate::cli_output::failed_since(command_output));
    crate::agent_hook::knowledge::refusal::explain(code);
    // The command returned: from here a signal kills as it always did, so
    // the row is written once, below.
    {
        let _span = crate::phase_telemetry::span("command_interruption_monitor_stop");
        drop(interrupted_scope);
    }
    if mode == CompatibilityMode::Normal && !internal_hook && !idle_delivery_poll(code) {
        let ended = std::time::Instant::now();
        if record_outcome {
            record_command_outcome(args, code, error.as_deref());
        }
        record_command_metric(
            args,
            code,
            started,
            ended,
            crate::cli_output::emitted_bytes_since(command_output),
            &spans,
        );
    }
    code
}

#[derive(Debug, PartialEq, Eq)]
enum ErrorRendering {
    Json(String),
    Text(String),
    Diagnostic(String),
}

pub fn json_requested(args: &[String]) -> bool {
    let mut args = args.iter();
    while let Some(argument) = args.next() {
        if argument == "--" {
            break;
        }
        if VALUE_FLAGS.contains(&argument.as_str()) {
            args.next();
            continue;
        }
        if matches!(argument.as_str(), "--json" | "--json-output") {
            return true;
        }
    }
    false
}

fn render_cli_error(
    args: &[String],
    code: u8,
    message: &str,
    output_attempted: bool,
) -> ErrorRendering {
    if json_requested(args) {
        if output_attempted {
            // Keep an already-started report as the only stdout document,
            // while preserving the failure reason and any recovery handoff.
            // This also covers a partial stdout write, where appending a
            // second JSON value could not repair the first one.
            return ErrorRendering::Diagnostic(message.to_string());
        }
        let mut error = serde_json::json!({
            "code": code,
            "message": message,
        });
        // A refusal with a structured next step (a closed session whose
        // checkout must be restored first) carries it as data.
        if let Some(action) = crate::session_auto_close::take_refusal_action() {
            error["action"] = action;
        }
        ErrorRendering::Json(
            serde_json::json!({
                "schema": "aethyme.broker-error/v1",
                "error": error,
            })
            .to_string(),
        )
    } else {
        ErrorRendering::Text(message.to_string())
    }
}

fn emit_cli_error(rendering: ErrorRendering) {
    match rendering {
        ErrorRendering::Json(json) => out!("{}", json),
        ErrorRendering::Text(message) => eprintln!("Error: {message}"),
        ErrorRendering::Diagnostic(message) => eprintln!("Error: {message}"),
    }
}

fn error_output_for_command(
    args: &[String],
    code: u8,
    message: &str,
    output_attempted: bool,
) -> (u8, ErrorRendering) {
    (
        code,
        render_cli_error(args, code, message, output_attempted),
    )
}

fn report_command_error(args: &[String], code: u8, message: &str, output_attempted: bool) -> u8 {
    let before = crate::cli_output::snapshot();
    let (code, rendering) = error_output_for_command(args, code, message, output_attempted);
    emit_cli_error(rendering);
    crate::cli_output::exit_code_after_output(before, code)
}

/// Render an error raised by router preflight before broker dispatch.
/// The JSON form is a standalone, versioned error envelope.
pub fn report_dispatch_error(args: &[String], code: u8, message: &str) -> u8 {
    report_command_error(args, code, message, false)
}

/// Keep the repository's primary checkout current before broker commands
/// inspect it. A linked session worktree is never moved here; it has the
/// explicit `broker sync --session <id>` path instead.
fn maybe_fast_forward_main_checkout(args: &[String], mode: &CompatibilityMode) {
    // A new session fetches its own upstream and allocates an independent
    // checkout. Scanning or moving the primary checkout is unrelated work,
    // can wait on its index, and can run expensive user Git hooks.
    let creates_new_session = match args.first().map(String::as_str) {
        // Parse flags rather than scanning raw tokens: task/path values may
        // themselves equal an option. Invalid requests need no maintenance.
        Some("start") => !parse(&args[1..])
            .is_ok_and(|parsed| parsed.adopt || parsed.reuse || parsed.replace_stale),
        Some("start-agent") => true,
        _ => false,
    };
    if creates_new_session || !matches!(mode, CompatibilityMode::Normal) || routine_status(args) {
        return;
    }
    // Only the everyday public commands keep the checkout current. Hooks run
    // inside a Git operation (a commit, a push) and must never move HEAD
    // under it, and advanced plumbing (`git`, `gh`, `gates`, …, resolved
    // here without its `advanced` prefix) acts on the checkout exactly as its
    // caller found it, within its own time budget.
    if !matches!(
        args.first().map(String::as_str),
        Some("status" | "start" | "sync" | "push" | "submit" | "train" | "finish")
    ) {
        return;
    }
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    let Ok(checkout) = crate::GitRepo::discover(&cwd) else {
        return;
    };
    let Ok(main_root) = checkout.main_root() else {
        return;
    };
    let (Ok(checkout_root), Ok(main_root)) =
        (checkout.root().canonicalize(), main_root.canonicalize())
    else {
        return;
    };
    if checkout_root != main_root {
        return;
    }

    let trigger = safe_command_surface(args)
        .map(|surface| format!("broker.{surface}"))
        .unwrap_or_else(|| "broker.unknown".to_string());
    let attempt = crate::main_checkout_sync::foreground_attempt(&checkout, &main_root, &trigger);
    let observed = attempt.observed;
    match attempt.outcome {
        crate::main_checkout_sync::SyncOutcome::Current
        | crate::main_checkout_sync::SyncOutcome::NoUpstream => {}
        crate::main_checkout_sync::SyncOutcome::Held(hold) => {
            // A switched-off sync and a checkout parked on another branch are
            // deliberate states: recorded for `status`, not repeated here on
            // every command.
            report_main_checkout_hold(&hold);
        }
        crate::main_checkout_sync::SyncOutcome::Advanced {
            from,
            to,
            commits,
            remaining,
        } => {
            let branch = observed.branch.unwrap_or_default();
            let upstream_ref = observed.upstream_ref.unwrap_or_default();
            let payload = crate::events::broker_checkout_fast_forwarded_payload(
                &trigger,
                &branch,
                &upstream_ref,
                &from,
                &to,
            );
            let recorded = crate::BrokerStore::open_in_repo(&main_root).and_then(|mut store| {
                store.append_event(
                    crate::events::BROKER_CHECKOUT_FAST_FORWARDED,
                    None,
                    Some(&payload),
                )
            });
            crate::warn_unrecorded("record the main-checkout fast-forward event", recorded);
            eprintln!(
                "Updated main checkout: {branch} fast-forwarded from {from} to {to} ({upstream_ref})."
            );
            if let Some(count) = observed.local_changes.filter(|count| *count > 0) {
                eprintln!("  {commits} commit(s); {count} local change(s) left as they were.");
            }
            if let Some(hold) = remaining {
                report_main_checkout_hold(&hold);
            }
        }
    }
}

/// Print why the primary checkout was held, except for deliberate states
/// (sync switched off, another branch checked out, `status` leaving a dirty
/// checkout to the background sync), which `status` reports instead.
fn report_main_checkout_hold(hold: &crate::main_checkout_sync::Hold) {
    if !matches!(
        hold.reason,
        crate::SyncReason::Disabled
            | crate::SyncReason::NotOnDefaultBranch
            | crate::SyncReason::DeferredToBackground
    ) {
        report_main_checkout_unchanged(&hold.message, &hold.command);
    }
}

fn report_main_checkout_unchanged(reason: &str, command: &str) {
    eprintln!("warning: left the main checkout unchanged: {reason}. Run: {command}");
}

#[derive(Debug)]
enum UsageError {
    Help,
    Message(String),
    Exit { message: String, code: u8 },
    SilentExit(u8),
}

impl<E: std::fmt::Display + 'static> From<E> for UsageError {
    fn from(err: E) -> Self {
        // `?` funnels every error through here, so this is the one place a
        // typed broker error can keep its class as an exit code.
        let typed = (&err as &dyn std::any::Any).downcast_ref::<crate::BrokerOpError>();
        if let Some(error) = typed {
            telemetry::set_outcome_reason(crate::exit_status::reason_for_broker_error(error));
        }
        let code = typed.map_or(
            crate::exit_status::FAILED,
            crate::exit_status::for_broker_error,
        );
        if code == crate::exit_status::FAILED {
            UsageError::Message(err.to_string())
        } else {
            UsageError::Exit {
                message: err.to_string(),
                code,
            }
        }
    }
}

/// Cloned per pull request by `review tick`, which routes many of them from one
/// parse of one command line.
#[derive(Clone)]
struct Parsed {
    read_only_snapshot: bool,
    /// `read_only_snapshot` was set only because this is routine status (not
    /// by a compatibility read-only open): such a status
    /// still keeps broker storage untouched, but may start the scheduled GC
    /// service's background rebind.
    routine_status_snapshot: bool,
    /// Why `read_only_snapshot` is set; refusals quote it.
    read_only_compatibility: Option<ReadOnlyCompatibility>,
    /// `status --summary`: skip the per-session lease refresh (#182).
    summary: bool,
    /// `status --compact`: the default JSON form since compact became the
    /// default; still accepted, and refused only beside `--full`.
    compact: bool,
    session_view: bool,
    /// `status --full`: the full `StatusView` document.
    full: bool,
    status_revision: Option<String>,
    refresh: bool,
    positional: Vec<String>,
    task: Option<String>,
    cmd: Option<String>,
    target: Option<String>,
    repository: Option<String>,
    /// Explicit review target. Unlike `--pr`, this is only meaningful on
    /// `start` and `start-agent`, where it refuses an integration-tip lane.
    pull_request: Option<i64>,
    scope: Option<String>,
    effect: Option<String>,
    outcome: Option<String>,
    inspect_remote: bool,
    reason: Option<String>,
    agent: Option<String>,
    repo_name: Option<String>,
    tab_name: Option<String>,
    short_name: Option<String>,
    ai_provider: Option<String>,
    pr_number: Option<i64>,
    open_pr: bool,
    preverify: bool,
    /// `push --plan`: describe the push and do not push.
    push_plan: bool,
    session: Option<i64>,
    to_session: Option<i64>,
    /// `note send --from automation:<name>` (#1238).
    note_from: Option<String>,
    /// `note ack --automation-id`.
    automation_note_id: Option<i64>,
    cross_session: Option<i64>,
    ref_write_acknowledged: bool,
    note_id: Option<i64>,
    /// Opaque durable guarded-exec receipt id.
    exec_receipt: Option<String>,
    message: Option<String>,
    entry: Option<i64>,
    confirm: Option<String>,
    broker_bin: Option<PathBuf>,
    operation: Option<String>,
    before: Option<i64>,
    limit: Option<u32>,
    /// `gc trash drain --max-minutes`.
    max_minutes: Option<u32>,
    detail: bool,
    active: bool,
    status: Option<String>,
    provider: Option<String>,
    adapter: Option<String>,
    worker: Option<String>,
    policy: Option<String>,
    error_code: Option<String>,
    watch_id: Option<i64>,
    /// `deliveries subscribe --repo-watch`: a repository watch id (#606).
    repo_watch_id: Option<i64>,
    /// `watch repo start` filters and options (#606).
    include_drafts: bool,
    include_existing: bool,
    exclude_authors: Option<String>,
    auto_watch: bool,
    generation: Option<i64>,
    events: Option<String>,
    ttl_seconds: Option<i64>,
    /// `leases wait --timeout`, `finish --timeout`, and `exec --timeout` values, in seconds.
    timeout_seconds: Option<u64>,
    wait: Option<String>,
    since: Option<i64>,
    kind: Option<String>,
    keep_days: Option<i64>,
    /// `insights --days`: reporting window in days. `0` means all history.
    days: Option<i64>,
    /// `broker metrics --window`: duration such as `24h` or `7d`.
    window: Option<String>,
    scorecard: Option<String>,
    /// `broker metrics --format`: `json` or `table`.
    output_format: Option<String>,
    /// `insights --session-limit`: cap on per-session rows.
    session_limit: Option<i64>,
    /// `insights --pull-request-limit`: cap on per-pull-request rows.
    pull_request_limit: Option<i64>,
    seconds: Option<u64>,
    upstream: Option<String>,
    base: Option<String>,
    head: Option<String>,
    /// `proof stats --lane`: `breeze` (default), `flight` or `cert`.
    lane: Option<String>,
    resolution_file: Option<PathBuf>,
    tabs_file: Option<PathBuf>,
    review_type: Option<String>,
    review_state: Option<String>,
    note: Option<String>,
    verdict: Option<String>,
    completed_for_commit: Option<String>,
    reviewer_provider: Option<String>,
    reviewer_model: Option<String>,
    /// Read the change from the provider rather than the working directory.
    ///
    /// `review run` normally describes the checkout it is standing in. A tick
    /// visits many pull requests and stands in none of them, so it asks the
    /// provider for the files and commit messages instead.
    from_provider: bool,
    /// `review boundary-check --worktree-policy`: read the policy from the
    /// working tree rather than the base commit.
    worktree_policy: bool,
    /// `review boundary-check --report-existing`: list the forbidden imports
    /// already on the default branch instead of measuring a change.
    report_existing: bool,
    write_resolution_template: Option<PathBuf>,
    worktree: Option<PathBuf>,
    title: Option<String>,
    /// `issues upsert --fingerprint`: the outcome key (#1238).
    fingerprint: Option<String>,
    /// `issues upsert --body-file`.
    body_file: Option<PathBuf>,
    /// `issues upsert --label`, repeatable.
    labels: Vec<String>,
    /// `issues upsert --resolve`.
    resolve: bool,
    /// `outcomes report --source` (#1238).
    outcome_source: Option<String>,
    /// `outcomes report --failed`.
    outcome_failed: bool,
    /// `outcomes report --recovered`.
    outcome_recovered: bool,
    /// `outcomes report --key`.
    outcome_key: Option<String>,
    /// `owners --commits`: the landed range to resolve (#1238).
    commits: Option<String>,
    output: Option<PathBuf>,
    grant_out: Option<PathBuf>,
    cleanup_command: Option<String>,
    form: Option<PathBuf>,
    follow: bool,
    json: bool,
    force: bool,
    check: bool,
    dispatch: bool,
    reuse: bool,
    /// `start --new`: never reuse an idle or parked session of the same work.
    new_session: bool,
    /// `start --adopt`: register an existing worktree (formerly `adopt`).
    adopt: bool,
    replace_stale: bool,
    /// `--take-over`: move a session held by another live agent to this one.
    take_over: bool,
    /// `start --stack-on <session>`: start on top of that session's branch.
    stack_on: Option<i64>,
    /// `sync --unstack`: move a stacked session onto the default branch.
    unstack: bool,
    all: bool,
    all_cleaned: bool,
    closed_before_ms: Option<i64>,
    cleanup_after_session: Option<i64>,
    cleanup_batch: bool,
    allow_adopted: bool,
    /// `--archive-ignored-directories`: a resolve plan archives ignored
    /// directories nothing catalogues as regenerable file by file instead
    /// of refusing.
    archive_ignored_directories: bool,
    retire: bool,
    archive: bool,
    abandon: bool,
    duplicate_of: Option<i64>,
    keep_worktree: bool,
    chau7: bool,
    fix_version: bool,
    with_gate: bool,
    apply: bool,
    /// `resources pressure --reclaim-mcp` with `--idle-hours <n>`.
    reclaim_mcp: bool,
    idle_hours: Option<u64>,
    /// `main-checkout rescue --fetch`: fetch the default branch first.
    fetch: bool,
    dry_run: bool,
    /// `proof run --detach`: start the run in the background and return.
    detach: bool,
    include_active_gate_cache: bool,
    exclude_orphans: bool,
    /// `gc plan`/`gc apply`: request exhaustive inventory instead of the
    /// default deadline-bound operator scan.
    full_scan: bool,
    service_directory: Option<PathBuf>,
    request_key: Option<String>,
    deadline_ms: Option<i64>,
    /// `worktrees --measure`: walk every checkout instead of a budget.
    measure: bool,
    /// `gates affected --timings`: emit the timing object instead of the array.
    timings: bool,
    destructive: bool,
    no_wait: bool,
    allow_parallel: bool,
    queue_timeout_seconds: Option<u64>,
    sync_integration: bool,
    allow_main_checkout: bool,
    no_cache: bool,
    probe: bool,
    only: Option<String>,
    stdout: bool,
    include_task: bool,
    offline: bool,
    required_mode: Option<String>,
    planned_paths: Vec<String>,
    declared_scopes: Vec<String>,
    exec_command: Vec<String>,
    non_interactive: bool,
    /// `merge-chain` tuning: merge method, poll interval, timeouts, gates workflow.
    merge_chain: MergeChainFlags,
    /// Every flag spelled on the command line, in order, as written (`--` for
    /// the command separator). `validate_flags` checks these against the
    /// subcommand's entry in `FLAG_RULES`.
    given_flags: Vec<String>,
}

fn parse(args: &[String]) -> Result<Parsed, UsageError> {
    let mut parsed = Parsed {
        read_only_snapshot: false,
        routine_status_snapshot: false,
        read_only_compatibility: None,
        summary: false,
        compact: false,
        session_view: false,
        full: false,
        status_revision: None,
        refresh: false,
        positional: Vec::new(),
        task: None,
        cmd: None,
        target: None,
        repository: None,
        pull_request: None,
        scope: None,
        effect: None,
        outcome: None,
        inspect_remote: false,
        reason: None,
        agent: None,
        repo_name: None,
        tab_name: None,
        short_name: None,
        ai_provider: None,
        pr_number: None,
        open_pr: false,
        preverify: false,
        push_plan: false,
        session: None,
        to_session: None,
        note_from: None,
        automation_note_id: None,
        cross_session: None,
        ref_write_acknowledged: false,
        note_id: None,
        exec_receipt: None,
        message: None,
        entry: None,
        confirm: None,
        broker_bin: None,
        operation: None,
        before: None,
        limit: None,
        max_minutes: None,
        detail: false,
        active: false,
        status: None,
        provider: None,
        adapter: None,
        worker: None,
        policy: None,
        error_code: None,
        watch_id: None,
        repo_watch_id: None,
        include_drafts: false,
        include_existing: false,
        exclude_authors: None,
        auto_watch: false,
        generation: None,
        events: None,
        ttl_seconds: None,
        timeout_seconds: None,
        wait: None,
        since: None,
        kind: None,
        keep_days: None,
        days: None,
        window: None,
        scorecard: None,
        output_format: None,
        session_limit: None,
        pull_request_limit: None,
        seconds: None,
        upstream: None,
        base: None,
        head: None,
        lane: None,
        resolution_file: None,
        tabs_file: None,
        review_type: None,
        review_state: None,
        note: None,
        verdict: None,
        completed_for_commit: None,
        reviewer_provider: None,
        reviewer_model: None,
        from_provider: false,
        worktree_policy: false,
        report_existing: false,
        write_resolution_template: None,
        worktree: None,
        title: None,
        fingerprint: None,
        body_file: None,
        labels: Vec::new(),
        resolve: false,
        outcome_source: None,
        outcome_failed: false,
        outcome_recovered: false,
        outcome_key: None,
        commits: None,
        output: None,
        grant_out: None,
        cleanup_command: None,
        form: None,
        follow: false,
        json: false,
        force: false,
        check: false,
        dispatch: false,
        reuse: false,
        new_session: false,
        adopt: false,
        replace_stale: false,
        take_over: false,
        stack_on: None,
        unstack: false,
        all: false,
        all_cleaned: false,
        closed_before_ms: None,
        cleanup_after_session: None,
        cleanup_batch: false,
        allow_adopted: false,
        archive_ignored_directories: false,
        retire: false,
        archive: false,
        abandon: false,
        duplicate_of: None,
        keep_worktree: false,
        chau7: false,
        fix_version: false,
        with_gate: false,
        apply: false,
        reclaim_mcp: false,
        idle_hours: None,
        fetch: false,
        dry_run: false,
        detach: false,
        include_active_gate_cache: false,
        exclude_orphans: false,
        full_scan: false,
        service_directory: None,
        request_key: None,
        deadline_ms: None,
        measure: false,
        timings: false,
        destructive: false,
        no_wait: false,
        allow_parallel: false,
        queue_timeout_seconds: None,

        sync_integration: false,
        allow_main_checkout: false,
        no_cache: false,
        probe: false,
        only: None,
        stdout: false,
        include_task: false,
        offline: false,
        required_mode: None,
        planned_paths: Vec::new(),
        declared_scopes: Vec::new(),
        exec_command: Vec::new(),
        non_interactive: false,
        merge_chain: MergeChainFlags::default(),
        given_flags: Vec::new(),
    };
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg.starts_with('-') {
            parsed.given_flags.push(arg.clone());
        }
        match arg.as_str() {
            "--" => {
                parsed.exec_command = iter.cloned().collect();
                break;
            }
            "--json" | "--json-output" => parsed.json = true,
            "--non-interactive" => parsed.non_interactive = true,
            "--summary" => parsed.summary = true,
            "--compact" => parsed.compact = true,
            "--session-view" => parsed.session_view = true,
            "--full" => parsed.full = true,
            "--plan" => parsed.push_plan = true,
            "--since-revision" => {
                parsed.status_revision = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--since-revision requires a value".into(),
                        ))?
                        .clone(),
                );
            }
            "--refresh" => parsed.refresh = true,
            "--follow" => parsed.follow = true,
            "--since" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--since requires a value".into()))?;
                parsed.since = Some(value.parse().map_err(|_| {
                    UsageError::Message("--since must be an integer event id".into())
                })?);
            }
            "--before" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--before requires a value".into()))?;
                parsed.before = Some(value.parse().map_err(|_| {
                    UsageError::Message("--before must be an integer operation id".into())
                })?);
            }
            "--max-minutes" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--max-minutes requires a value".into()))?;
                parsed.max_minutes = Some(value.parse().map_err(|_| {
                    UsageError::Message("--max-minutes must be a positive integer".into())
                })?);
            }
            "--limit" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--limit requires a value".into()))?;
                parsed.limit = Some(value.parse().map_err(|_| {
                    UsageError::Message("--limit must be a positive integer".into())
                })?);
            }
            "--detail" => parsed.detail = true,
            "--active" => parsed.active = true,
            "--force" => parsed.force = true,
            "--check" => parsed.check = true,
            "--dispatch" => parsed.dispatch = true,
            "--reuse" => parsed.reuse = true,
            "--new" => parsed.new_session = true,
            "--adopt" => parsed.adopt = true,
            "--all" => parsed.all = true,
            "--all-cleaned" => parsed.all_cleaned = true,
            "--closed-before-ms" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--closed-before-ms requires a value".into(),
                ))?;
                parsed.closed_before_ms = Some(value.parse().map_err(|_| {
                    UsageError::Message(
                        "--closed-before-ms must be a UTC timestamp in milliseconds".into(),
                    )
                })?);
            }
            "--after-session" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--after-session requires a value".into(),
                ))?;
                parsed.cleanup_after_session = Some(value.parse().map_err(|_| {
                    UsageError::Message("--after-session must be a non-negative session id".into())
                })?);
            }
            "--archive" => parsed.archive = true,
            "--batch" => parsed.cleanup_batch = true,
            "--allow-adopted" => parsed.allow_adopted = true,
            "--archive-ignored-directories" => parsed.archive_ignored_directories = true,
            "--retire" => parsed.retire = true,
            "--abandon" => parsed.abandon = true,
            "--duplicate-of" => {
                parsed.duplicate_of = Some(
                    iter.next()
                        .and_then(|raw| raw.parse::<i64>().ok().filter(|id| *id > 0))
                        .ok_or(UsageError::Message(
                            "--duplicate-of requires a positive session id".into(),
                        ))?,
                );
            }
            "--keep-worktree" => parsed.keep_worktree = true,
            "--open-pr" => parsed.open_pr = true,
            "--preverify" => parsed.preverify = true,
            "--chau7" => parsed.chau7 = true,
            "--fix-version" => parsed.fix_version = true,
            "--with-gate" => parsed.with_gate = true,
            "--apply" => parsed.apply = true,
            "--reclaim-mcp" => parsed.reclaim_mcp = true,
            "--idle-hours" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--idle-hours requires a value".into()))?;
                parsed.idle_hours = Some(value.parse().ok().filter(|hours| *hours > 0).ok_or(
                    UsageError::Message("--idle-hours must be a positive whole number".into()),
                )?);
            }
            "--fetch" => parsed.fetch = true,
            "--dry-run" => parsed.dry_run = true,
            "--detach" => parsed.detach = true,
            "--include-active-gate-cache" => parsed.include_active_gate_cache = true,
            "--exclude-orphans" => parsed.exclude_orphans = true,
            "--full-scan" => parsed.full_scan = true,
            "--service-directory" | "--request-key" | "--deadline-ms" => {
                if parsed
                    .given_flags
                    .iter()
                    .filter(|flag| *flag == arg)
                    .count()
                    != 1
                {
                    return Err(UsageError::Message(format!("{arg} must not be repeated")));
                }
                let value = iter
                    .next()
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        UsageError::Message(format!("{arg} requires a nonempty value"))
                    })?;
                match arg.as_str() {
                    "--service-directory" => parsed.service_directory = Some(value.into()),
                    "--request-key" => parsed.request_key = Some(value.clone()),
                    _ => {
                        parsed.deadline_ms = Some(value.parse().map_err(|_| {
                            UsageError::Message(
                                "--deadline-ms requires integer UTC milliseconds".into(),
                            )
                        })?)
                    }
                }
            }
            "--measure" => parsed.measure = true,
            "--timings" => parsed.timings = true,
            "--from-provider" => parsed.from_provider = true,
            "--worktree-policy" => parsed.worktree_policy = true,
            "--report-existing" => parsed.report_existing = true,
            "--no-wait" => parsed.no_wait = true,
            "--inspect-remote" => parsed.inspect_remote = true,
            "--queue-timeout" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--queue-timeout requires a value in seconds".into(),
                ))?;
                parsed.queue_timeout_seconds = Some(value.parse().map_err(|_| {
                    UsageError::Message(
                        "--queue-timeout must be an integer number of seconds".into(),
                    )
                })?);
            }
            "--destructive" => parsed.destructive = true,
            flag @ ("--merge-method" | "--poll-seconds" | "--checks-timeout" | "--main-timeout"
            | "--dispatch-after" | "--gates-workflow") => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message(format!("{flag} requires a value")))?;
                parsed.merge_chain.set(flag, value)?;
            }
            "--allow-parallel" => parsed.allow_parallel = true,
            "--sync-integration" => parsed.sync_integration = true,
            "--allow-main-checkout" => parsed.allow_main_checkout = true,
            "--no-cache" => parsed.no_cache = true,
            // Accepted for compatibility: every submit verifies only.
            "--verify-only" => {}
            "--probe" => parsed.probe = true,
            "--only" => {
                parsed.only = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--only requires a gate name".into()))?
                        .clone(),
                )
            }
            "--stdout" => parsed.stdout = true,
            "--wait" => {
                parsed.wait = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--wait requires a duration".into()))?
                        .clone(),
                )
            }
            "--grant-out" => {
                parsed.grant_out = Some(PathBuf::from(
                    iter.next()
                        .ok_or(UsageError::Message("--grant-out requires a path".into()))?,
                ))
            }
            "--cleanup-command" => {
                parsed.cleanup_command = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--cleanup-command requires a shell command".into(),
                        ))?
                        .clone(),
                )
            }
            "--include-task" => parsed.include_task = true,
            "--include-drafts" => parsed.include_drafts = true,
            "--include-existing" => parsed.include_existing = true,
            "--auto-watch" => parsed.auto_watch = true,
            "--exclude-authors" => {
                parsed.exclude_authors = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--exclude-authors requires a comma-separated list of logins".into(),
                        ))?
                        .clone(),
                );
            }
            "--repo-watch" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--repo-watch requires a value".into()))?;
                parsed.repo_watch_id = Some(value.parse().map_err(|_| {
                    UsageError::Message(
                        "--repo-watch must be an integer repository watch id".into(),
                    )
                })?);
            }
            "--offline" => parsed.offline = true,
            "--require" => {
                parsed.required_mode = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--require requires a readiness level".into(),
                        ))?
                        .clone(),
                )
            }
            "--replace-stale" => parsed.replace_stale = true,
            "--take-over" => parsed.take_over = true,
            "--unstack" => parsed.unstack = true,
            "--stack-on" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--stack-on requires a session id".into(),
                ))?;
                parsed.stack_on = Some(value.parse().map_err(|_| {
                    UsageError::Message("--stack-on must be an integer session id".into())
                })?);
            }
            "--path" => parsed.planned_paths.push(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--path requires a repository-relative path".into(),
                    ))?
                    .clone(),
            ),
            // Repeatable: a session may name several targets up front.
            // `--scope` is already the coordinated-operation resource, so the
            // session's own targets are claimed, parallel to `leases claim`.
            "--claim" => parsed.declared_scopes.push(
                iter.next()
                    .ok_or(UsageError::Message(
                        "--claim requires kind:value[=operation], e.g. symbol:Name=replace".into(),
                    ))?
                    .clone(),
            ),
            "--kind" => {
                parsed.kind = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--kind requires a value".into()))?
                        .clone(),
                )
            }
            "--keep-days" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--keep-days requires a value".into()))?;
                parsed.keep_days =
                    Some(value.parse().map_err(|_| {
                        UsageError::Message("--keep-days must be an integer".into())
                    })?);
            }
            "--seconds" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--seconds requires a value".into()))?;
                parsed.seconds = Some(value.parse().map_err(|_| {
                    UsageError::Message("--seconds must be a non-negative integer".into())
                })?);
            }
            "--days" => {
                // `0` is meaningful and not a typo: it asks for all recorded
                // history, which is expressed as having no window at all.
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--days requires a value".into()))?;
                parsed.days = Some(value.parse().map_err(|_| {
                    UsageError::Message("--days must be a non-negative integer".into())
                })?);
            }
            "--scorecard" => {
                parsed.scorecard = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--scorecard requires a pinned comparison JSON object".into(),
                        ))?
                        .clone(),
                );
            }
            "--window" => {
                parsed.window = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--window requires a duration".into()))?
                        .clone(),
                );
            }
            "--format" => {
                parsed.output_format = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--format requires json or table".into(),
                        ))?
                        .clone(),
                );
            }
            "--session-limit" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--session-limit requires a value".into(),
                ))?;
                parsed.session_limit = Some(value.parse().map_err(|_| {
                    UsageError::Message("--session-limit must be a non-negative integer".into())
                })?);
            }
            "--pull-request-limit" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--pull-request-limit requires a value".into(),
                ))?;
                parsed.pull_request_limit = Some(value.parse().map_err(|_| {
                    UsageError::Message(
                        "--pull-request-limit must be a non-negative integer".into(),
                    )
                })?);
            }
            "--upstream" => {
                parsed.upstream = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--upstream requires a ref".into()))?
                        .clone(),
                )
            }
            "--base" => {
                parsed.base = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--base requires a ref".into()))?
                        .clone(),
                )
            }
            "--lane" => {
                parsed.lane = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--lane requires a lane".into()))?
                        .clone(),
                )
            }
            "--head" => {
                parsed.head = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--head requires a ref".into()))?
                        .clone(),
                )
            }
            "--tabs-file" => {
                parsed.tabs_file = Some(PathBuf::from(
                    iter.next()
                        .ok_or(UsageError::Message("--tabs-file requires a path".into()))?
                        .clone(),
                ));
            }
            "--type" => {
                parsed.review_type = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--type requires a review type".into()))?
                        .clone(),
                )
            }
            "--state" => {
                parsed.review_state = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--state requires a state".into()))?
                        .clone(),
                )
            }
            "--note" => {
                parsed.note = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--note requires text".into()))?
                        .clone(),
                )
            }
            "--verdict" => {
                parsed.verdict = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--verdict requires a value".into()))?
                        .clone(),
                )
            }
            "--completed-for-commit" => {
                parsed.completed_for_commit = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--completed-for-commit requires a commit".into(),
                        ))?
                        .clone(),
                )
            }
            "--reviewer-provider" => {
                parsed.reviewer_provider = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--reviewer-provider requires a provider".into(),
                        ))?
                        .clone(),
                )
            }
            "--reviewer-model" => {
                parsed.reviewer_model = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--reviewer-model requires a model".into(),
                        ))?
                        .clone(),
                )
            }
            "--resolution-file" => {
                parsed.resolution_file = Some(PathBuf::from(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--resolution-file requires a path".into(),
                        ))?
                        .clone(),
                ))
            }
            "--write-resolution-template" => {
                parsed.write_resolution_template = Some(PathBuf::from(iter.next().ok_or(
                    UsageError::Message("--write-resolution-template requires a path".into()),
                )?))
            }
            "--worktree" => {
                parsed.worktree = Some(PathBuf::from(
                    iter.next()
                        .ok_or(UsageError::Message("--worktree requires a path".into()))?
                        .clone(),
                ))
            }
            "--commits" => {
                parsed.commits = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--commits requires a range such as <from>..<to>".into(),
                        ))?
                        .clone(),
                )
            }
            "--fingerprint" => {
                parsed.fingerprint = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--fingerprint requires a value".into()))?
                        .clone(),
                )
            }
            "--body-file" => {
                parsed.body_file = Some(PathBuf::from(
                    iter.next()
                        .ok_or(UsageError::Message("--body-file requires a path".into()))?
                        .clone(),
                ))
            }
            "--label" => parsed.labels.push(
                iter.next()
                    .ok_or(UsageError::Message("--label requires a value".into()))?
                    .clone(),
            ),
            "--resolve" => parsed.resolve = true,
            "--failed" => parsed.outcome_failed = true,
            "--recovered" => parsed.outcome_recovered = true,
            "--source" => {
                parsed.outcome_source = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--source requires <kind>:<name>".into(),
                        ))?
                        .clone(),
                )
            }
            "--key" => {
                parsed.outcome_key = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--key requires a value".into()))?
                        .clone(),
                )
            }
            "--title" => {
                parsed.title = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--title requires a value".into()))?
                        .clone(),
                )
            }
            "--output" => {
                parsed.output = Some(PathBuf::from(
                    iter.next()
                        .ok_or(UsageError::Message("--output requires a path".into()))?
                        .clone(),
                ))
            }
            "--form" => {
                parsed.form = Some(PathBuf::from(
                    iter.next()
                        .ok_or(UsageError::Message("--form requires a path".into()))?
                        .clone(),
                ))
            }
            "--task" | "--set" => {
                let text = iter
                    .next()
                    .ok_or(UsageError::Message(format!("{arg} requires a value")))?
                    .trim();
                if text.is_empty() {
                    return Err(UsageError::Message(format!(
                        "{arg} cannot be blank: say what the session is for"
                    )));
                }
                parsed.task = Some(text.to_owned());
            }
            "--broker-bin" => {
                parsed.broker_bin = Some(PathBuf::from(iter.next().ok_or_else(|| {
                    UsageError::Message("--broker-bin requires an absolute router path".into())
                })?));
            }
            "--cmd" => {
                parsed.cmd = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--cmd requires a value".into()))?
                        .clone(),
                )
            }
            "--target" => {
                parsed.target = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--target requires a value".into()))?
                        .clone(),
                )
            }
            "--repo" => {
                parsed.repository = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--repo requires owner/name".into()))?
                        .clone(),
                )
            }
            "--repo-name" => {
                parsed.repo_name = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--repo-name requires a value".into()))?
                        .clone(),
                )
            }
            "--tab-name" => {
                parsed.tab_name = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--tab-name requires a value".into()))?
                        .clone(),
                )
            }
            "--short-name" => {
                parsed.short_name = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--short-name requires a value".into()))?
                        .clone(),
                )
            }
            "--ai-provider" => {
                parsed.ai_provider = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--ai-provider requires a value".into()))?
                        .clone(),
                )
            }
            "--scope" => {
                parsed.scope = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--scope requires a value".into()))?
                        .clone(),
                )
            }
            "--effect" => {
                parsed.effect = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--effect requires a value".into()))?
                        .clone(),
                )
            }
            "--outcome" => {
                parsed.outcome = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--outcome requires a value".into()))?
                        .clone(),
                )
            }
            "--status" => {
                parsed.status = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--status requires a value".into()))?
                        .clone(),
                )
            }
            "--provider" => {
                parsed.provider = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--provider requires a value".into()))?
                        .clone(),
                )
            }
            "--adapter" => {
                parsed.adapter = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--adapter requires a value".into()))?
                        .clone(),
                )
            }
            "--worker" => {
                parsed.worker = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--worker requires a value".into()))?
                        .clone(),
                )
            }
            "--policy" => {
                parsed.policy = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--policy requires a value".into()))?
                        .clone(),
                )
            }
            "--error-code" => {
                parsed.error_code = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--error-code requires a value".into()))?
                        .clone(),
                )
            }
            "--watch" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--watch requires a value".into()))?;
                parsed.watch_id = Some(value.parse().map_err(|_| {
                    UsageError::Message("--watch must be an integer watch id".into())
                })?);
            }
            "--generation" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--generation requires a value".into()))?;
                parsed.generation =
                    Some(value.parse().map_err(|_| {
                        UsageError::Message("--generation must be an integer".into())
                    })?);
            }
            "--events" => {
                parsed.events = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--events requires a value".into()))?
                        .clone(),
                )
            }
            "--reason" => {
                parsed.reason = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--reason requires a value".into()))?
                        .clone(),
                )
            }
            "--agent" => {
                parsed.agent = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--agent requires a value".into()))?
                        .clone(),
                )
            }
            "--pr" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--pr requires a value".into()))?;
                parsed.pr_number = Some(value.parse().map_err(|_| {
                    UsageError::Message("--pr must be an integer PR number".into())
                })?);
            }
            "--pull-request" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--pull-request requires a positive integer".into(),
                ))?;
                let number = value.parse::<i64>().map_err(|_| {
                    UsageError::Message("--pull-request must be a positive integer".into())
                })?;
                if number <= 0 {
                    return Err(UsageError::Message(
                        "--pull-request must be a positive integer".into(),
                    ));
                }
                parsed.pull_request = Some(number);
            }
            "--session" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--session requires a value".into()))?;
                parsed.session = Some(value.parse().map_err(|_| {
                    UsageError::Message("--session must be an integer session id".into())
                })?);
            }
            "--receipt" => {
                parsed.exec_receipt = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--receipt requires a value".into()))?
                        .clone(),
                );
            }
            "--ref-write-acknowledged" => parsed.ref_write_acknowledged = true,
            "--cross-session" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--cross-session requires a session id".into(),
                ))?;
                parsed.cross_session = Some(value.parse().map_err(|_| {
                    UsageError::Message("--cross-session must be an integer session id".into())
                })?);
            }
            "--from" => {
                parsed.note_from = Some(
                    iter.next()
                        .ok_or(UsageError::Message(
                            "--from requires automation:<name>".into(),
                        ))?
                        .clone(),
                )
            }
            "--automation-id" => {
                let value = iter.next().ok_or(UsageError::Message(
                    "--automation-id requires a value".into(),
                ))?;
                parsed.automation_note_id = Some(value.parse().map_err(|_| {
                    UsageError::Message("--automation-id must be an integer note id".into())
                })?);
            }
            "--to-session" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--to-session requires a value".into()))?;
                parsed.to_session = Some(value.parse().map_err(|_| {
                    UsageError::Message("--to-session must be an integer session id".into())
                })?);
            }
            "--id" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--id requires a value".into()))?;
                parsed.note_id =
                    Some(value.parse().map_err(|_| {
                        UsageError::Message("--id must be an integer note id".into())
                    })?);
            }
            "--message" => {
                parsed.message = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--message requires a value".into()))?
                        .clone(),
                );
            }
            "--entry" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--entry requires a value".into()))?;
                parsed.entry = Some(value.parse().map_err(|_| {
                    UsageError::Message("--entry must be an integer queue entry id".into())
                })?);
            }
            "--confirm" => {
                parsed.confirm = Some(
                    iter.next()
                        .ok_or(UsageError::Message("--confirm requires a value".into()))?
                        .clone(),
                )
            }
            "--operation" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--operation requires a value".into()))?;
                parsed.operation = Some(value.clone());
            }
            "--timeout" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--timeout requires seconds".into()))?;
                parsed.timeout_seconds = Some(value.parse().map_err(|_| {
                    UsageError::Message("--timeout must be a whole number of seconds".into())
                })?);
            }
            "--ttl" => {
                let value = iter
                    .next()
                    .ok_or(UsageError::Message("--ttl requires a value".into()))?;
                parsed.ttl_seconds = Some(value.parse().map_err(|_| {
                    UsageError::Message("--ttl must be an integer number of seconds".into())
                })?);
            }
            "-h" | "--help" => return Err(UsageError::Help),
            other if other.starts_with('-') => {
                return Err(UsageError::Message(format!("unknown flag {other}")));
            }
            positional => parsed.positional.push(positional.to_string()),
        }
    }
    Ok(parsed)
}

fn open_broker(read_only_snapshot: bool) -> Result<Broker, UsageError> {
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    if read_only_snapshot {
        Ok(Broker::open_snapshot(&cwd)?)
    } else {
        Ok(Broker::open(&cwd)?)
    }
}

fn open_broker_for_explicit_worktree_root_recovery() -> Result<Broker, UsageError> {
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    Ok(Broker::open_for_explicit_worktree_root_recovery(&cwd)?)
}

/// Starting or adopting a session is the one useful moment to surface a
/// stale installed broker. The check is advisory and writes to stderr so a
/// `--json` session report remains machine-readable.
fn warn_stale_broker_binary(broker: &Broker) {
    broker.warn_base_failure_incidents();
    if let Some(warning) = crate::version::broker_start_warning(broker.main_root()) {
        eprintln!("warning: {warning}");
    }
}

/// Set the read-only snapshot flags in their one order: the router's
/// compatibility read-only open first, then routine status. A routine status
/// is an observation, including advisory delivery: it does not migrate or
/// create storage or mark notes delivered merely by polling. It remembers that
/// it is merely routine only when no compatibility open already set the flag,
/// which is what [`gc_service_may_repair`] reads.
fn mark_read_only_snapshot(args: &[String], mode: &CompatibilityMode, parsed: &mut Parsed) {
    if let CompatibilityMode::ReadOnlySnapshot(compatibility) = mode {
        parsed.read_only_snapshot = true;
        parsed.read_only_compatibility = Some(compatibility.clone());
    }
    if routine_status(args) {
        parsed.routine_status_snapshot = !parsed.read_only_snapshot;
        parsed.read_only_snapshot = true;
    }
}

/// Whether this status may start the scheduled GC service's one background
/// rebind (`gc service status` in a detached child). Every status that may
/// write may, and so does a routine status, whose snapshot is read-only by
/// design rather than by necessity; a compatibility read-only open (the broker
/// database is newer than this binary) may not.
fn gc_service_may_repair(parsed: &Parsed) -> bool {
    !parsed.read_only_snapshot || parsed.routine_status_snapshot
}

fn run_inner(args: &[String], mode: &CompatibilityMode) -> Result<(), UsageError> {
    let Some(subcommand) = args.first() else {
        return Err(UsageError::Help);
    };
    // Publication commands use `--pr` as a switch. Other commands use a
    // pull-request number. Normalize the switch before shared parsing.
    let rest: Vec<String> = if matches!(subcommand.as_str(), "push" | "advance") {
        let separator = args
            .iter()
            .position(|arg| arg == "--")
            .unwrap_or(args.len());
        args[1..]
            .iter()
            .enumerate()
            .map(|(index, arg)| {
                if arg == "--pr" && index + 1 < separator {
                    "--open-pr".to_string()
                } else {
                    arg.clone()
                }
            })
            .collect()
    } else {
        args[1..].to_vec()
    };
    let mut parsed = {
        let _span = crate::phase_telemetry::span("command_arguments_parse");
        parse(&rest).map_err(|error| {
            if subcommand == "operations" && args.get(1).map(String::as_str) == Some("reconcile") {
                match error {
                    UsageError::Message(message)
                        if !message.contains(OPERATIONS_RECONCILE_USAGE) =>
                    {
                        operations_reconcile_error(message)
                    }
                    other => other,
                }
            } else {
                error
            }
        })?
    };
    mark_read_only_snapshot(args, mode, &mut parsed);
    if subcommand == "exec-status" {
        parsed.read_only_snapshot = true;
    }
    // `start` is the one public verb that merges by flag: registering an
    // existing worktree and spawning a process keep their own handlers.
    let subcommand = &match subcommand.as_str() {
        "start" if parsed.adopt || parsed.reuse || parsed.replace_stale => "adopt".to_string(),
        "start" if parsed.cmd.is_some() => "start-agent".to_string(),
        other => other.to_string(),
    };
    // Validate submit's optional exact-candidate requests before
    // advisory delivery or session admission touches broker state.
    enum SubmitMode {
        Direct,
        Queued(i64),
        Batch(crate::merge::BatchRequest),
        Preverify,
    }
    let submit_mode = if subcommand == "submit" {
        match parsed.positional.as_slice() {
            [] => SubmitMode::Direct,
            [action, base, members @ ..] if action == "batch" => SubmitMode::Batch(
                crate::merge::BatchRequest::parse(base, members).ok_or_else(|| {
                    UsageError::Exit {
                        message: "submit batch requires an exact fetched base and two to sixteen distinct session=head pairs".into(),
                        code: crate::exit_status::USAGE,
                    }
                })?,
            ),
            [action, id] if action == "queued" => SubmitMode::Queued(
                id.parse::<i64>().ok().filter(|id| *id > 0).ok_or_else(|| UsageError::Exit {
                    message: "submit queued requires a positive coordinator session ID".into(),
                    code: crate::exit_status::USAGE,
                })?,
            ),
            [action, head, base]
                if action == "preverify"
                    && [head, base].iter().all(|oid| {
                        matches!(oid.len(), 40 | 64)
                            && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
                    }) =>
            {
                SubmitMode::Preverify
            }
            [unknown, ..] => {
                return Err(UsageError::Exit {
                    message: if unknown == "preverify" {
                        "submit preverify requires an exact published head and fetched base object ID".into()
                    } else if unknown == "queued" {
                        "submit queued requires a coordinator session ID".into()
                    } else {
                        surface::unsupported_submit_subcommand(unknown)
                    },
                    code: crate::exit_status::USAGE,
                });
            }
        }
    } else {
        SubmitMode::Direct
    };
    if subcommand == "advance" && !parsed.positional.is_empty() {
        return Err(UsageError::Exit {
            message: "advance takes no positional arguments".into(),
            code: crate::exit_status::USAGE,
        });
    }
    let exec_status_request = if subcommand == "exec-status" {
        Some(validated_exec_status_request(&parsed)?)
    } else {
        None
    };
    // One declarative check replaces the per-flag guards that grew after #285:
    // a flag the subcommand never reads is refused rather than dropped.
    validate_flags(subcommand, &parsed)?;
    if subcommand == "commit" {
        if parsed.read_only_snapshot {
            return Err(read_only_refusal(
                &parsed,
                "broker commit",
                "run it from the live session worktree",
            ));
        }
        if let Some(reason) = crate::git::session_commit_git_environment_refusal() {
            return Err(UsageError::Message(reason.into()));
        }
        crate::broker::validate_session_commit_args(&parsed.exec_command)
            .map_err(UsageError::Message)?;
    }
    let reclaim_action = if subcommand == "reclaim" {
        Some(parse_reclaim_action(&parsed)?)
    } else {
        None
    };
    let task_lease_command = task_lease_command_class(subcommand, &parsed);
    if task_lease_command == TaskLeaseCommandClass::ObservationOnly {
        parsed.read_only_snapshot = true;
    }
    // Resolve through a non-mutating snapshot first, then acquire the exact
    // session guard before advisory delivery, holder admission, or a handler
    // can open mutable broker state and run maintenance.
    let session_operation = if task_lease_command
        == TaskLeaseCommandClass::ClosedSessionAdministration
    {
        None
    } else {
        acquire_session_operation_context(
            &parsed,
            subcommand == "finish" || closed_session_command_reaches_handler(subcommand, &parsed),
            task_lease_command == TaskLeaseCommandClass::SessionRead,
        )?
    };
    if subcommand == "advance" {
        if parsed.read_only_snapshot {
            return Err(read_only_refusal(
                &parsed,
                "broker advance",
                "run it from the live session worktree",
            ));
        }
        parsed.session = parsed
            .session
            .or_else(|| session_operation.as_ref().map(|context| context.session_id));
        if session_operation.is_none() {
            return Err(UsageError::Exit {
                message: "advance requires a live session in this repository".into(),
                code: crate::exit_status::REFUSED,
            });
        }
    }
    surface_command_advisories(subcommand, &parsed);
    // A closed `finish` is an idempotent recovery path, not new work for the
    // session. The guarded snapshot above already established that the row is
    // closed, and its shared operation guard stays held through the handler.
    // Holder admission still applies to open sessions and every other command.
    if matches!(
        subcommand.as_str(),
        "advance" | "submit" | "commit" | "finish"
    ) && aethyme_engine::knowledge_service::switch::explicitly_on(&[
        // Upkeep and approval questions: the repository setting does not ask.
        "AETHYME_KNOWLEDGE_K6",
        "AETHYME_KNOWLEDGE_K6_AUTO",
    ]) && let Some(context) = session_operation.as_ref().filter(|c| c.session_open)
    {
        knowledge_maintenance::check(context);
    }
    let closed_finish_retry = subcommand == "finish"
        && session_operation
            .as_ref()
            .is_some_and(|context| !context.session_open);
    if !closed_finish_retry {
        admit_session_holder(subcommand, &parsed)?;
    }
    let heartbeat = if subcommand == "heartbeat" {
        Some(heartbeat_session_task_lease(session_operation.as_ref())?)
    } else if session_operation
        .as_ref()
        .is_some_and(|context| context.session_open)
        && task_lease_command == TaskLeaseCommandClass::GuardedWork
    {
        if crate::file_lock::session_operation_guard_supported() {
            heartbeat_session_task_lease(session_operation.as_ref())?;
        }
        None
    } else if session_operation
        .as_ref()
        .is_some_and(|context| context.session_open)
        && task_lease_command == TaskLeaseCommandClass::OtherWork
    {
        downgrade_unsupported_session_operation(session_operation.as_ref())?;
        None
    } else {
        if session_operation
            .as_ref()
            .is_some_and(|context| context.session_open)
            && task_lease_command == TaskLeaseCommandClass::SessionRead
        {
            note_task_lease_read_allowed(session_operation.as_ref());
        }
        None
    };

    restore_parked_checkout_for_command(subcommand, &parsed, session_operation.as_ref())?;

    match subcommand.as_str() {
        "readiness" => run_readiness(parsed)?,
        "worktree-root" => run_worktree_root(parsed)?,
        "adopt" => run_adopt(parsed)?,
        "start" => run_start(parsed)?,
        "start-agent" => run_start_agent(parsed)?,
        "report" => run_report(parsed)?,
        "quality-report" => run_quality_report(parsed)?,
        "issues" => run_issues(parsed)?,
        "outcomes" => run_outcomes(parsed)?,
        "external-events" => run_external_events(parsed)?,
        "reclaim" => {
            let action = reclaim_action.ok_or_else(|| {
                UsageError::Message("reclaim action validation was skipped".into())
            })?;
            run_reclaim(parsed, action)?;
        }
        "deliveries" => run_deliveries(parsed)?,
        "review" => run_review(parsed)?,
        "review-thread" => run_review_thread(parsed)?,
        "prepare" => run_prepare(parsed)?,
        "console" => run_console(parsed)?,
        "resources" => run_resources(parsed)?,
        "agents" => run_agents(parsed)?,
        "owners" => run_owners(parsed)?,
        "leases" => run_leases(parsed)?,
        "ownership" => run_ownership(parsed)?,
        "exec" => run_exec(parsed)?,
        "commit" => run_commit(parsed)?,
        "exec-status" => {
            let request = exec_status_request.ok_or_else(|| {
                UsageError::Message("exec-status request validation was skipped".into())
            })?;
            run_exec_status(parsed.json, request)?;
        }
        "git" | "gh" => run_git_gh(parsed, subcommand)?,
        "merge-chain" => run_merge_chain(parsed)?,
        "advisories" => run_advisories(parsed)?,
        "exposures" => run_exposures(parsed)?,
        "main-checkout" => main_checkout::run_main_checkout(parsed)?,
        "main-graph" => main_graph::run_main_graph(parsed)?,
        "proof" => proof::run_proof(parsed)?,
        "note" => run_note(parsed)?,
        "operations" => run_operations(parsed)?,
        "gates" => run_gates(parsed)?,
        "watch" => run_pull_request_watch(parsed)?,
        "pr" => run_pr(parsed)?,
        "hooks" => run_hooks(parsed)?,
        "submit" => match submit_mode {
            SubmitMode::Direct => run_submit(parsed, None)?,
            SubmitMode::Queued(id) => run_submit(parsed, Some(id))?,
            SubmitMode::Batch(request) => submit::run_submit_batch(parsed, request)?,
            SubmitMode::Preverify => advance::run_preverify(parsed)?,
        },
        "advance" => advance::run_advance(parsed)?,
        "push" => run_push(parsed)?,
        "sync" => run_sync(parsed)?,
        "repair" => run_repair(parsed)?,
        "representation" => run_representation(parsed)?,
        "checkpoint" => run_checkpoint(parsed)?,
        "queue" => run_queue(parsed)?,
        "integration" => run_integration(parsed)?,
        "status" => run_status(parsed)?,
        "events" => run_events(parsed)?,
        "metrics" => run_metrics(parsed)?,
        "train" => run_train(parsed)?,
        "insights" => run_insights(parsed)?,
        "blockers" => run_blockers(parsed)?,
        "unblock" => run_unblock(parsed)?,
        "doctor" => run_doctor(parsed)?,
        "quick-test" => run_quick_test(parsed)?,
        "trust" => run_trust_command(&parsed)?,
        "verify-loop" | "e2e" => run_verify_loop(parsed)?,
        "init" => run_init(parsed)?,
        "certify" | "scaffold" => run_certify_scaffold(parsed, subcommand)?,
        "handoff" => run_handoff(parsed)?,
        "task" => run_task(parsed)?,
        "heartbeat" => run_heartbeat(
            parsed,
            heartbeat.ok_or_else(|| {
                UsageError::Message("session heartbeat requires an acquired operation guard".into())
            })?,
        )?,
        "finish" => run_finish(parsed)?,
        "close" => run_close(parsed)?,
        "gc" => run_gc(parsed)?,
        "worktrees" => run_worktrees(parsed)?,
        "storage" => run_storage(parsed)?,
        "cleanup" => run_cleanup(parsed)?,
        "-h" | "--help" => return Err(UsageError::Help),
        other => {
            return Err(UsageError::Message(format!(
                "unknown broker subcommand {other:?} — see `aethyme broker --help`"
            )));
        }
    }
    Ok(())
}

/// A session command that needs the checkout of an open session whose
/// checkout was parked recreates it first (see `broker::park`); the restored
/// checkout is reported on stderr. A restore that cannot complete refuses
/// the command with the one command that retries it.
fn restore_parked_checkout_for_command(
    subcommand: &str,
    parsed: &Parsed,
    context: Option<&SessionOperationContext>,
) -> Result<(), UsageError> {
    let Some(context) = context else {
        return Ok(());
    };
    if !context.session_open
        || parsed.read_only_snapshot
        || !crate::broker::command_restores_parked_checkout(subcommand)
    {
        return Ok(());
    }
    let parked = {
        let store = crate::BrokerStore::open_snapshot_in_repo(&context.main_root)?;
        crate::broker::parked_checkout_in(&store, context.session_id).is_some()
    };
    if !parked {
        return Ok(());
    }
    let broker = open_broker(false)?;
    if let Some(restored) = broker.restore_parked_checkout(context.session_id)? {
        for line in restored.lines(context.session_id) {
            eprintln!("{line}");
        }
    }
    Ok(())
}

/// Commands that can delete a checkout, a branch or reclaimed storage. They
/// resolve Git with a probe this process runs, never from the per-user probe
/// cache: a cached acceptance cannot see a wrapper whose behaviour changed
/// while its file did not. Deletion primitives re-check on their own
/// (`git::ensure_fresh_git_verdict`), so a command missing here is slower to
/// refuse, never weaker.
fn command_can_discard_work(args: &[String]) -> bool {
    matches!(
        args.first().map(String::as_str),
        Some("finish" | "close" | "cleanup" | "gc" | "reclaim" | "storage" | "worktrees")
    )
}

/// Commands that act for a session, and so must come from its holder (#393).
const HOLDER_GUARDED: &[&str] = &[
    "advance",
    "submit",
    "push",
    "sync",
    "train",
    "finish",
    "close",
    "git",
    "gh",
    "commit",
    "review-thread",
    "heartbeat",
    "task",
];

struct SessionOperationContext {
    main_root: std::path::PathBuf,
    session_id: i64,
    session_open: bool,
    /// For a session read only: the latest holder binding, read from the
    /// snapshot the guard was revalidated against, so counting a read the
    /// task lease used to refuse needs no store open of its own.
    read_holder_event: Option<crate::Event>,
    _guard: crate::file_lock::SessionOperationGuard,
}

/// Acquire a shared per-session guard before any mutating broker open can run
/// maintenance. Explicit IDs are checked against a read-only snapshot. With
/// no ID, only the exact current registered worktree is eligible; no arbitrary
/// path or parent-directory inference is used. `finish` may inspect a closed
/// row under the same guard to preserve its idempotent recovery path; new work
/// remains refused for every other command.
fn acquire_session_operation_context(
    parsed: &Parsed,
    allow_closed: bool,
    read_holder: bool,
) -> Result<Option<SessionOperationContext>, UsageError> {
    if parsed.read_only_snapshot {
        return Ok(None);
    }
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(_) if parsed.session.is_none() => return Ok(None),
        Err(error) => {
            return Err(UsageError::Message(format!(
                "cannot resolve the current checkout for session guard: {error}"
            )));
        }
    };
    let checkout = match crate::GitRepo::discover(&cwd) {
        Ok(checkout) => checkout,
        Err(_) if parsed.session.is_none() => return Ok(None),
        Err(error) => {
            return Err(UsageError::Message(format!(
                "cannot resolve the repository for session guard: {error}"
            )));
        }
    };
    let main_root = match checkout.main_root() {
        Ok(main_root) => main_root,
        Err(_) if parsed.session.is_none() => return Ok(None),
        Err(error) => {
            return Err(UsageError::Message(format!(
                "cannot resolve the primary repository for session guard: {error}"
            )));
        }
    };
    if parsed.session.is_none() && checkout.root() == main_root {
        return Ok(None);
    }
    if !main_root.join(crate::BROKER_DB_RELPATH).is_file() {
        return Ok(None);
    }
    let store = crate::BrokerStore::open_snapshot_in_repo(&main_root)?;
    let session_id = match parsed.session {
        Some(session_id) => session_id,
        None => match store.session_for_worktree(checkout.root().to_string_lossy().as_ref())? {
            Some(session) => session.id,
            None => {
                // Closed sessions do not resolve from their checkout. When the
                // broker closed this one itself, say so; the command goes on.
                if let Some(notice) = crate::session_auto_close::closed_checkout_notice(
                    &store,
                    checkout.root().to_string_lossy().as_ref(),
                ) {
                    eprintln!("note: {notice}");
                }
                return Ok(None);
            }
        },
    };
    match store.session(session_id) {
        Ok(_) => {}
        Err(crate::BrokerError::SessionNotFound(_)) => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let guard = crate::file_lock::try_acquire_session_operation_guard(
        &main_root,
        session_id,
        crate::file_lock::SessionOperationLockMode::Shared,
    )?
    .ok_or_else(|| {
        UsageError::Message(format!(
            "session {session_id} is being retired; retry this command after maintenance finishes"
        ))
    })?;
    // Retirement may win after the read-only lookup but before the shared
    // guard is acquired. Revalidate the row while holding the guard so a
    // stale explicit ID cannot start work on a session that has already
    // crossed its retirement CAS.
    let current_store = crate::BrokerStore::open_snapshot_in_repo(&main_root)?;
    let current = current_store
        .session(session_id)
        .map_err(|error| match error {
            crate::BrokerError::SessionNotFound(_) => UsageError::Message(format!(
                "session {session_id} was retired before this command could start"
            )),
            other => other.into(),
        })?;
    let session_open =
        current.cleanup_state == crate::SessionCleanupState::Open && !current.status.is_closed();
    if !session_open && !allow_closed {
        // Names an automatic close and how to continue, when the broker
        // closed the session itself.
        return Err(UsageError::Message(
            crate::session_auto_close::closed_session_refusal(&current_store, session_id),
        ));
    }
    if parsed.session.is_none() {
        let checkout_root = checkout.root().to_string_lossy().into_owned();
        let current_binding = current_store.session_for_worktree(&checkout_root)?;
        if current_binding.as_ref().map(|session| session.id) != Some(session_id)
            || current.worktree_path != checkout_root
        {
            return Err(UsageError::Message(
                "the current checkout stopped resolving to the same open broker session while acquiring its operation guard".into(),
            ));
        }
    }
    let read_holder_event = if read_holder && session_open {
        current_store
            .latest_session_holder_event(session_id)
            .ok()
            .flatten()
    } else {
        None
    };
    Ok(Some(SessionOperationContext {
        main_root,
        session_id,
        session_open,
        read_holder_event,
        _guard: guard,
    }))
}

/// Commands with an existing session ownership or active-work protocol renew
/// the holder lease. Read-only polling stays observation-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskLeaseCommandClass {
    /// Read-only inspection must not extend the lease or downgrade it.
    ObservationOnly,
    /// Existing command protocols leave durable witnesses for child use.
    GuardedWork,
    /// Known session work without a child-lifetime witness drops finite
    /// expiry authority before it starts.
    OtherWork,
    /// A read that may still write broker bookkeeping (lease refresh,
    /// advisory delivery), so it keeps a writable open, but starts no work
    /// for the session: a finite task lease neither refuses, renews nor
    /// downgrades it, whoever runs it.
    SessionRead,
    /// Administrative cleanup acts on an already-closed session and must not
    /// be rejected by the open-session admission fence or renew its task lease.
    ClosedSessionAdministration,
    /// Invalid command names never reach a handler and cannot use a session.
    NoSessionWork,
}

fn task_lease_command_class(subcommand: &str, parsed: &Parsed) -> TaskLeaseCommandClass {
    let action = parsed.positional.first().map(String::as_str);
    let nested_action = parsed.positional.get(1).map(String::as_str);
    if sessionless_automation_command(subcommand, parsed)
        || gc_service_administration(subcommand, parsed)
    {
        return TaskLeaseCommandClass::NoSessionWork;
    }
    match subcommand {
        "prepare" if action == Some("status") => TaskLeaseCommandClass::ObservationOnly,
        // A push plan reads the remote branch and pushes nothing.
        "push" if parsed.push_plan => TaskLeaseCommandClass::ObservationOnly,
        "leases" if matches!(action, None | Some("plan" | "explain" | "export")) => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "note" if action == Some("list") => TaskLeaseCommandClass::ObservationOnly,
        "ownership" if matches!(action, None | Some("list")) => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "hooks" if matches!(action, Some("status" | "snippet")) => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "review" if action == Some("show") => TaskLeaseCommandClass::ObservationOnly,
        "representation" if matches!(action, None | Some("scan" | "status")) => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "cleanup"
            if matches!(action, Some("audit" | "jj-workspaces"))
                || (parsed.all_cleaned && !parsed.apply) =>
        {
            TaskLeaseCommandClass::ObservationOnly
        }
        "cleanup" => TaskLeaseCommandClass::ClosedSessionAdministration,
        "operations" if matches!(action, None | Some("list" | "show")) => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "operations" if action == Some("stats") => TaskLeaseCommandClass::ObservationOnly,
        "gates" if matches!(action, Some("status" | "manifest" | "scope")) => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "gates" if action == Some("incidents") && nested_action == Some("list") => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "events" if action != Some("prune") => TaskLeaseCommandClass::ObservationOnly,
        "external-events" if matches!(action, Some("list" | "show")) => {
            TaskLeaseCommandClass::ObservationOnly
        }
        "report"
            if matches!(action, Some("list" | "show"))
                || (action == Some("render") && parsed.output.is_none()) =>
        {
            TaskLeaseCommandClass::ObservationOnly
        }
        "quality-report" if action == Some("plan") => TaskLeaseCommandClass::ObservationOnly,
        "deliveries" if action == Some("list") => TaskLeaseCommandClass::ObservationOnly,
        "watch"
            if (matches!(action, Some("pr" | "repo"))
                && matches!(nested_action, Some("list" | "show" | "events" | "batches")))
                || (action == Some("pr")
                    && nested_action == Some("monitoring")
                    && parsed.positional.get(2).map(String::as_str) == Some("status"))
                || (action == Some("pr")
                    && nested_action == Some("service")
                    && matches!(
                        parsed.positional.get(2).map(String::as_str),
                        Some("plan" | "status")
                    )) =>
        {
            TaskLeaseCommandClass::ObservationOnly
        }
        "handoff" | "metrics" | "insights" | "blockers" | "exec-status" | "queue" | "worktrees"
        | "owners" => TaskLeaseCommandClass::ObservationOnly,
        "reclaim" if action == Some("plan") => TaskLeaseCommandClass::ObservationOnly,
        "reclaim" => TaskLeaseCommandClass::OtherWork,
        "gc" if action == Some("plan") => TaskLeaseCommandClass::ObservationOnly,
        _ if session_read_command(subcommand, parsed) => TaskLeaseCommandClass::SessionRead,
        "advance" | "heartbeat" | "commit" | "exec" | "gh" | "git" | "prepare" | "push"
        | "submit" | "sync" | "train" => TaskLeaseCommandClass::GuardedWork,
        "gates" if matches!(action, Some("run" | "pre-push")) => TaskLeaseCommandClass::GuardedWork,
        "resources" if action == Some("artifact-run") => TaskLeaseCommandClass::GuardedWork,
        "leases"
            if matches!(
                action,
                Some("claim" | "release" | "request-release" | "ack" | "decline" | "wait")
            ) =>
        {
            TaskLeaseCommandClass::GuardedWork
        }
        "note" if matches!(action, Some("send" | "ack")) => TaskLeaseCommandClass::GuardedWork,
        "task" if parsed.task.is_some() => TaskLeaseCommandClass::GuardedWork,
        "task" => TaskLeaseCommandClass::ObservationOnly,
        "ownership" if matches!(action, Some("claim" | "release")) => {
            TaskLeaseCommandClass::GuardedWork
        }
        "status" | "readiness" | "worktree-root" | "adopt" | "start" | "start-agent" | "report"
        | "quality-report" | "external-events" | "deliveries" | "review" | "review-thread"
        | "console" | "resources" | "agents" | "ownership" | "merge-chain" | "advisories"
        | "exposures" | "main-checkout" | "main-graph" | "note" | "operations" | "gates"
        | "watch" | "pr" | "hooks" | "finish" | "close" | "gc" | "storage" | "unblock"
        | "doctor" | "quick-test" | "trust" | "verify-loop" | "e2e" | "init" | "certify"
        | "scaffold" | "checkpoint" | "integration" | "events" => TaskLeaseCommandClass::OtherWork,
        _ => TaskLeaseCommandClass::NoSessionWork,
    }
}

/// Reads that keep a writable broker open but act for no session: status,
/// the agent and host-resource inventories, and the plan/status forms of
/// otherwise state-changing commands. An agent asking what is going on must
/// never be told a task lease forbids it; that read as a block on repositories
/// where every path lease is advisory.
fn session_read_command(subcommand: &str, parsed: &Parsed) -> bool {
    let action = parsed.positional.first().map(String::as_str);
    match subcommand {
        "status" | "agents" | "readiness" => true,
        "resources" => {
            matches!(action, Some("list" | "plan" | "explain"))
                || (action == Some("pressure") && !parsed.apply)
        }
        "console" => matches!(action, None | Some("status" | "list")),
        "advisories" => action == Some("list"),
        "exposures" | "checkpoint" => action == Some("plan"),
        "main-checkout" => action == Some("rescue") && !parsed.apply,
        "main-graph" => action == Some("status"),
        "doctor" => (action.is_none() && !parsed.fix_version) || action == Some("plan"),
        "worktree-root" | "storage" => {
            action.is_none() || (subcommand == "storage" && action == Some("plan"))
        }
        "trust" => action == Some("status"),
        "merge-chain" => parsed.dry_run,
        "integration" => {
            action == Some("reconcile")
                && !parsed.apply
                && parsed.write_resolution_template.is_none()
        }
        _ => false,
    }
}

/// Commands an automation runs for itself, without a session. The cwd may
/// still be a registered session's worktree, so they must not renew that
/// session's task lease or mark its advisories delivered. They still write,
/// so they are not observation-only.
fn sessionless_automation_command(subcommand: &str, parsed: &Parsed) -> bool {
    subcommand == "note"
        && parsed.positional.first().map(String::as_str) == Some("send")
        && parsed.note_from.is_some()
}

/// `gc service …` administers this repository's scheduled GC service, not a
/// session's work, and a routine `broker status` may start `gc service
/// status` in a detached child from the main checkout. So none of its actions
/// surfaces (and marks delivered) a session's advisories, opens the broker
/// store writable to do so, or renews or downgrades a session's task lease.
fn gc_service_administration(subcommand: &str, parsed: &Parsed) -> bool {
    subcommand == "gc" && parsed.positional.first().map(String::as_str) == Some("service")
}

/// These operations need to reach their domain handler for the established
/// closed-session refusal or lifecycle action. They still hold the shared
/// operation guard, and open sessions follow the normal heartbeat/downgrade
/// path below.
fn closed_session_command_reaches_handler(subcommand: &str, parsed: &Parsed) -> bool {
    matches!(
        (subcommand, parsed.positional.first().map(String::as_str)),
        ("leases", Some("claim"))
            | ("review", Some("request" | "unlock" | "reassign"))
            | ("reclaim", Some("apply"))
    )
}

fn heartbeat_session_task_lease(
    context: Option<&SessionOperationContext>,
) -> Result<crate::session_holder::TaskLeaseHeartbeat, UsageError> {
    let context = context.ok_or_else(|| {
        UsageError::Message("heartbeat requires a registered session in this repository".into())
    })?;
    if !crate::file_lock::session_operation_guard_supported() {
        return Ok(crate::session_holder::TaskLeaseHeartbeat::LegacyProtected);
    }
    let crate::session_holder::Caller::Agent(caller) = crate::session_holder::caller() else {
        return Ok(crate::session_holder::TaskLeaseHeartbeat::NotHolder);
    };
    let mut store = crate::BrokerStore::open_in_repo(&context.main_root)?;
    let latest = store.latest_session_holder_event(context.session_id)?;
    if latest
        .as_ref()
        .is_some_and(crate::session_holder::task_lease_binding_present)
    {
        let bound_holder = latest
            .as_ref()
            .and_then(|event| event.payload_json.as_deref())
            .and_then(|payload| {
                serde_json::from_str::<crate::session_holder::AgentProcess>(payload).ok()
            });
        if bound_holder.as_ref() != Some(&caller) {
            return Err(UsageError::Message(format!(
                "session {} has a task lease bound to a different or unreadable holder; run the command as that holder or adopt the session first",
                context.session_id
            )));
        }
    }
    store
        .heartbeat_session_task_lease(context.session_id, &caller, crate::clock::epoch_ms())
        .map_err(UsageError::from)
}

/// A read from someone other than the finite task lease's holder used to be
/// refused as uncovered session work. It now runs; count the reads that
/// would have been refused (`task_lease_read_allowed`) so the change stays
/// measurable. It reuses the holder binding the session guard's snapshot
/// already read, and identifies the caller (a process-table read) only when
/// that binding is a finite task lease.
fn note_task_lease_read_allowed(context: Option<&SessionOperationContext>) {
    let _span = crate::phase_telemetry::span("task_lease_read_check");
    let Some(latest) = context.and_then(|context| context.read_holder_event.as_ref()) else {
        return;
    };
    if !crate::session_holder::task_lease_binding_present(latest) {
        return;
    }
    let bound_holder = latest.payload_json.as_deref().and_then(|payload| {
        serde_json::from_str::<crate::session_holder::AgentProcess>(payload).ok()
    });
    let caller = match crate::session_holder::caller() {
        crate::session_holder::Caller::Agent(caller) => Some(caller),
        crate::session_holder::Caller::Unidentified => None,
    };
    if bound_holder.is_none() || bound_holder != caller {
        crate::phase_telemetry::add("task_lease_read_allowed", std::time::Duration::ZERO);
    }
}

/// Before an opted-in session starts a command outside the known durable-child
/// protocols, remove its finite lease while the shared session guard is held.
/// This keeps the existing live-process protection authoritative for that
/// session until a guarded command explicitly upgrades it again.
fn downgrade_unsupported_session_operation(
    context: Option<&SessionOperationContext>,
) -> Result<(), UsageError> {
    let Some(context) = context else {
        return Ok(());
    };
    let caller = match crate::session_holder::caller() {
        crate::session_holder::Caller::Agent(caller) => Some(caller),
        crate::session_holder::Caller::Unidentified => None,
    };
    let mut store = crate::BrokerStore::open_in_repo(&context.main_root)?;
    match store.downgrade_session_task_lease_for_holder(
        context.session_id,
        caller.as_ref(),
        crate::clock::epoch_ms(),
    )? {
        crate::session_holder::TaskLeaseDowngrade::NotFinite
        | crate::session_holder::TaskLeaseDowngrade::Downgraded => Ok(()),
        crate::session_holder::TaskLeaseDowngrade::NotHolder => Err(UsageError::Message(
            crate::lease_wording::task_lease_holder_refusal(context.session_id),
        )),
    }
}

/// Refuse a command for a session that another live agent process holds,
/// unless `--take-over`. Anything this check cannot establish -- no broker
/// database, no such session, no `ps`, an unidentified caller -- lets the
/// command through to fail or succeed on its own terms.
fn admit_session_holder(subcommand: &str, parsed: &Parsed) -> Result<(), UsageError> {
    if parsed.read_only_snapshot || !HOLDER_GUARDED.contains(&subcommand) {
        return Ok(());
    }
    let Ok(cwd) = std::env::current_dir() else {
        return Ok(());
    };
    let Ok(checkout) = crate::GitRepo::discover(&cwd) else {
        return Ok(());
    };
    let Ok(main_root) = checkout.main_root() else {
        return Ok(());
    };
    if !main_root.join(crate::BROKER_DB_RELPATH).is_file() {
        return Ok(());
    }
    let mut store = crate::BrokerStore::open_in_repo(&main_root)?;
    let session_id = match parsed.session {
        Some(id) => id,
        None => match store.session_for_worktree(checkout.root().to_string_lossy().as_ref())? {
            Some(session) => session.id,
            None => return Ok(()),
        },
    };
    if store.session(session_id).is_err() {
        return Ok(());
    }
    admit_caller(&mut store, session_id, parsed.take_over)
}

/// [`admit_session_holder`] for a resolved session, reporting a transfer.
fn admit_caller(
    store: &mut crate::BrokerStore,
    session_id: i64,
    take_over: bool,
) -> Result<(), UsageError> {
    use crate::session_holder::{HolderCheck, ProcessTable, caller_in, reason};
    let Some(table) = ProcessTable::snapshot() else {
        return Ok(());
    };
    let caller = caller_in(
        &table,
        std::env::var(crate::session_holder::AGENT_PID_ENV)
            .ok()
            .as_deref(),
    );
    match crate::session_holder::admit(store, session_id, &caller, &table, take_over)? {
        HolderCheck::Bound {
            reason: why @ (reason::TAKE_OVER | reason::HOLDER_GONE),
        } => {
            eprintln!(
                "note: session {session_id} is now held by this agent ({})",
                if why == reason::TAKE_OVER {
                    "taken over from a live holder"
                } else {
                    "its previous holder is no longer running"
                }
            );
        }
        HolderCheck::UnknownBinding => {
            return Err(UsageError::Message(format!(
                "session {session_id} has unreadable holder metadata; refusing to replace its process-lifetime protection"
            )));
        }
        HolderCheck::Held | HolderCheck::Bound { .. } | HolderCheck::Unidentified => {}
    }
    Ok(())
}

/// Record the calling agent as the holder of a session it just started or
/// adopted, and the installed build that ran it. Best effort: the session
/// exists either way.
fn bind_caller_as_holder(store: &mut crate::BrokerStore, session_id: i64) {
    let caller = crate::session_holder::caller();
    if let Err(error) = crate::session_holder::bind(
        store,
        session_id,
        &caller,
        crate::session_holder::reason::REGISTERED,
    ) {
        eprintln!("warning: could not record session {session_id}'s holder: {error}");
    }
    // #293: the build that started or adopted the session, so a later swap
    // of the installed pair is reported instead of passing silently.
    crate::install_replacement::record(store, session_id);
}

/// Whether [`surface_command_advisories`] runs for this command at all.
/// Internal hooks are not interactive broker commands: pre-commit remains
/// quiet on success, while post-commit surfaces through run_post_commit after
/// its conflict radar and therefore does not print twice. Sessionless
/// automation and GC service administration act for no session.
fn surfaces_command_advisories(subcommand: &str, parsed: &Parsed) -> bool {
    !(matches!(subcommand, "hooks" | "readiness" | "storage")
        || sessionless_automation_command(subcommand, parsed)
        || gc_service_administration(subcommand, parsed))
}

/// Every broker invocation associated with a live session surfaces its
/// outstanding durable advisories and unread local notes on stderr. Stdout
/// remains untouched so all existing `--json` contracts stay parseable. This
/// is best effort: notification failure never changes command behavior, and
/// the delivery metric path never creates broker state for an offline read.
fn surface_command_advisories(subcommand: &str, parsed: &Parsed) {
    if !surfaces_command_advisories(subcommand, parsed) {
        return;
    }
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    let Ok(checkout) = crate::GitRepo::discover(&cwd) else {
        return;
    };
    let Ok(main_root) = checkout.main_root() else {
        return;
    };
    if !main_root.join(crate::BROKER_DB_RELPATH).is_file() {
        return;
    }
    let store = if parsed.read_only_snapshot {
        crate::BrokerStore::open_snapshot_in_repo(&main_root)
    } else {
        crate::BrokerStore::open_in_repo(&main_root)
    };
    let Ok(mut store) = store else {
        return;
    };
    let session_id = parsed.session.or_else(|| {
        store
            .session_for_worktree(checkout.root().to_string_lossy().as_ref())
            .ok()
            .flatten()
            .map(|session| session.id)
    });
    let Some(session_id) = session_id else {
        return;
    };
    let Ok(advisories) = store.outstanding_advisories_for_session(session_id) else {
        return;
    };
    if !parsed.read_only_snapshot {
        crate::warn_unrecorded(
            "record advisory delivery",
            store.record_advisories_shown(&advisories, crate::AdvisoryDeliverySurface::Command),
        );
    }
    for line in crate::advisories::session_notice_lines(&advisories) {
        eprintln!("{line}");
    }
    if let Ok(notes) = store.unread_session_notes(session_id) {
        for note in notes {
            eprintln!(
                "Unread broker note {} from session {}: {}",
                note.id, note.sender_session_id, note.message
            );
            eprintln!(
                "  acknowledge: aethyme broker advanced note ack --session {} --id {}",
                session_id, note.id
            );
        }
    }
    if let Ok(notes) = store.unread_automation_notes(session_id) {
        for note in notes {
            eprintln!(
                "Unread note {} from {}: {}",
                note.id, note.sender, note.message
            );
            eprintln!(
                "  acknowledge: aethyme broker advanced note ack --session {} --automation-id {}",
                session_id, note.id
            );
        }
    }
}
mod knowledge_maintenance;
