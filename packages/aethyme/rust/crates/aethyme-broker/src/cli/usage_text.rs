//! The usage text of `aethyme broker`.

pub(super) const USAGE: &str = "\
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
      broker.session.abandoned_unpushed event. A last submission that was
      rejected, conflicted or deferred does not stop it; one still in flight
      does: wait for it, or submit again when no submit is running any more,
      then abandon. Work the fetched default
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
  aethyme broker resources costs [<text>] [--days <n>] [--limit <n>] [--all] [--json]
      Show what the shell commands agents ran here used: memory, processor time
      and time taken, by command, with suggestions to make them cheaper. <text>
      keeps the commands whose name contains it; --days defaults to 7 (0 for
      all), --limit to 20, and --all includes other repositories.
  aethyme broker resources measure [--label <name>] -- <command> [args...]
      Run a command and report its time, processor time and memory next to the
      last run with the same label, to compare a script before and after a
      change. Its output and exit status pass through; the report goes to
      stderr. A script that appends a name to the file $AETHYME_MEASURE_MARKS
      starts a phase, measured on its own.
  aethyme broker resources measure [--label <name>] [--limit <n>] [--json]
      List this repository's measurements, newest last.
  aethyme broker resources memory [resume] [--json]
      Show how much memory is available and which agent-started processes the
      memory guard has paused. `resume` continues all of them now and keeps
      the guard from pausing anything for 10 minutes.
  aethyme broker resources acquire <request.json> [--wait <duration>] [--grant-out <path>] [--json]
      Atomically reserve the full bundle. --wait bounds contention retries.
      --grant-out atomically creates a mode-0600 private grant and keeps the
      ownership token out of command output.
  aethyme broker resources run <request.json> [--wait <duration>] [--cleanup-command <shell>] [--json] -- <command> ...
  aethyme broker resources run --units <1-6> [--label <name>] [--wait <duration>] [--json] -- <command> ...
      With --units, no request file: the command waits for that share of the
      6 units every heavy command on this host uses, and for memory.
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
