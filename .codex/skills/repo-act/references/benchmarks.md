# Repo Act lessons: Benchmarks, profiling and timing claims

- If the broker cannot allocate a disposable Playground because the temporary
  volume is below its recovery reserve, put the fixture roots on a volume with
  sufficient headroom and smoke-test session creation there. Keep all arms on
  the same volume. On macOS, a short temporary symlink to that directory can
  keep a compiler cache's Unix socket within the platform path limit.
  If the shared cache daemon still uses a retired session's temp path,
  set `RUSTC_WRAPPER=` for the isolated build and leave the daemon running.
  Pass the resolved directory to Codex sandboxed trials because the workspace
  sandbox rejects symlinked writable roots.
- For isolated `main-graph build` benchmarks, put the disposable Git fixture
  and an existing external `AETHYME_WORKTREE_ROOT` under the parent session
  scratch. Run a normal `broker start` in the fixture to establish its
  repository UUID marker before timing. `broker status`, `start --adopt`
  and `AETHYME_MAIN_GRAPH_DIR` alone do not create that marker, so a build
  refuses even with a fetched tracking ref. A fetched `origin/main` alone
  does not make the graph's tracking ref discoverable: set `origin/HEAD`
  (`git remote set-head origin -a`) or the current branch's upstream, then
  require `aethyme broker advanced main-graph status --json` to report
  `decision: build` before timing. Give each arm a separate
  `AETHYME_MAIN_GRAPH_DIR`, verify the same tracked commit, and close the
  fixture sessions before the parent scratch is reclaimed.
- For short CLI benchmarks, wait on OS process-exit notifications rather than
  adding a polling sleep to the measured wall time. Retain raw command receipts
  and normalize platform-specific CPU/RSS accounting. On Linux, a Python-launched
  child's `wait4` peak RSS can include the launcher's pre-exec high-water mark;
  use a small native supervisor and verify a large-parent/small-child control
  before trusting application memory figures. Exclude contaminated historical
  readings rather than treating a harness correction as a retroactive fix.
  Before long runs, exercise success, nonzero exit, and timeout controls through
  the exact runner; signal only the owned process group before reaping it.
  Verify semantic output equality before comparing speed. For a fast path
  conditioned on retained state, create that state through the real command
  and require a telemetry hit in the smoke test. Measure a fresh-state
  control too.
- For stdlib-only Python benchmark tests that execute generated
  `#!{sys.executable}` helpers, use a compatible interpreter whose path has no
  spaces when the prepared venv lives under a broker worktree path with spaces.
  Keep `TMPDIR` in the session scratch; a helper can exit 126 before its code
  runs even though the suite starts. Re-run the exact helper with both launch
  paths before attributing that failure to product code.
  For a direct benchmark script that imports sibling modules, use that
  interpreter without `-I`: isolated mode removes the script directory from
  `sys.path` and can fail with `ModuleNotFoundError` before the workload starts.
  Set `PYTHONDONTWRITEBYTECODE=1` and keep `TMPDIR` in the session scratch.
- For paired gate benchmarks, give every sample a fresh exact tree shared by
  both arms. Keep PATH and the tool environment stable so unrelated discovery
  caches behave normally. Count an avoided execution only when a reused verdict
  points to a fresh producer in that pair with the same execution profile.
  Record pair wall time and child work separately. To assess opportunistic
  batching, give both arms the same ready-time schedule and runner capacity.
  Measure ready-to-landing time including queue wait, alongside gate
  executions and total gate work. Include a lone ready change, staggered
  arrivals and changes that are already waiting. Timing from the point when
  all members are ready cannot show whether batching delayed the first one.
- Before timing broker session startup hooks, put the pinned build first on
  the fixture's PATH and verify the actual `SessionStart` payload arrives in
  the worker. Preserve the installed plugin's trust records, including
  `trusted_content_hash` where present, in an isolated Codex profile. Set
  `AETHYME_UPDATE_CHECK=off` in both arms.

  When measuring Git-free hook boundaries, trace the complete hook process
  with Git Trace2 and measure its caller-observed wall time. Internal dispatch
  spans can omit repository discovery done while writing the metric itself.
  Keep the same telemetry setting in both arms, and exercise the due-refresh
  or unread-note fallback separately from steady-state silent boundaries.
  Verify that both paths emit the same command label and that measured output
  bytes match actual stdout, including silence.
- For concurrent-agent comparisons, register both worktrees and their task
  scopes before launching either worker. Use the same ordered integration and
  repair rules in every arm, then verify both features on the final tree. A
  scripted peer applied after publication measures conflict repair only.
  Keep the setup coordinator from becoming the worker's session holder. Smoke
  test actual staging and publication in the worker sandbox, including the
  repair path. If the sandbox protects linked Git metadata, keep authoring
  sandboxed and have the coordinator stage only verified owned paths and
  publish in both arms. Include that work in the elapsed time.
- Keep latency budgets in versioned machine-readable data. Validate the warning
  policy with deterministic tests; assess elapsed time in dedicated performance
  runs rather than wall-clock assertions in ordinary tests. Match the recorded
  workload to the claimed scaling dimension: released lease history does not
  establish behavior with many sessions or worktrees. For status ownership
  scans, match closed-session rows, surviving checkout directories, and
  their `.git` pointers; missing paths bypass ownership checks. Retain
  complete CLI wall time, workload and binary identity, and raw samples.
  Do not equate an internal phase or coordinated-operation interval with
  end-to-end or network time. Use the existing non-gating performance workflow
  before adding builds.
- For full-status tail comparisons, match active path leases; lease-request
  counts, requester/holder diversity, active-holder overlap, and the number of
  request holders with recent lease-release events; event-kind distribution,
  payload bytes and database page footprint; retained operation/queue history;
  live and retained session/worktree state; and JSON output bytes. Verify seeded
  lease and liveness counts in the CLI result and retain phase telemetry for
  those same calls. Read each command-metric row from the fixture's explicit
  repository root before its temporary checkout is removed; a linked worktree
  may sit below an extra repository-identity directory. Keep the first call
  after seeding distinct from warmed calls when comparing phase timings.
  A freshly packed Playground can remain faster even when row counts match.
  During slow fixture setup, the last child-command receipt does not identify
  the active seed: history insertion runs in the benchmark process. Confirm
  the stage with a bounded stack sample or explicit seed progress before
  attributing the delay to a broker command.
  If an unrelated doctor, guard, sync or push action aborts a scaled fixture,
  preserve completed status receipts and report that failure separately. After
  confirming fixture seeding succeeded and the failure was outside status,
  rerun the same workload with `--status-only`. Verify complete compact/full
  samples and matching command telemetry. Keep this diagnostic-only report
  separate from the four warning-budget actions. State unmatched workload
  dimensions when the phases still diverge.
- Treat a Playground benchmark as complete only after the runner writes its
  report and removes the disposable fixture root. Set the child `TMPDIR` to
  that root so the synthetic repository sits beneath it; verify containment
  before running, or detached maintenance may recreate the root after cleanup.
  Successful child commands followed by transient `ENOTEMPTY` during cleanup
  are diagnostic receipts, not a completed run. Retry cleanup within a bound,
  including a quiet-period check for late recreation, and report a persistent
  error. Rerun the affected arm. Check report presence, sample counts, command
  exits and continued root absence together.
- For broker performance fixtures, command success is not enough: assert the
  intended production profile with its recorded operation/profile witness and
  verify the exact expected effects. A successful broad fallback is a
  different scenario, not evidence for a narrow-path optimization. Validate
  semantic results and source, binary, and fixture provenance before comparing
  timings; unsupported or mismatched profiles, incomplete output, and missing
  witnesses are unavailable samples, never eligible timings.
- For Git ref-backend benchmarks, compare both loose and packed files-backend
  refs with reftable at matching counts. Record actual ref layout and shared
  object history; the backend name alone does not define a fair baseline.
- In promoted-history fixtures, separate source-content preservation,
  all-parent reachability and first-parent candidate enumeration. Promotion
  may rewrite source ancestry; verify the exact expected tree and record both
  commit sets rather than assuming a merge topology from a commit subject.
  Retain those checks with the measurement provenance.
- For broker command performance, inspect the repository's local
  `.aethyme/logs/command-metrics.jsonl` before estimating timing from agent
  transcripts. Filter by command, outcome and observation period; report the
  number of records with phase timings separately from all invocations.
  When comparing releases, group command metrics by `aethyme_version` and
  audit events by `metadata_json.aethyme_version`. Keep unlabeled events in an
  unknown cohort. A process started before rollout can write after the
  installation timestamp.
  Command and phase measurements describe recorded workloads, not a controlled
  before/after benchmark; use isolated Playground samples for that comparison.
- For per-phase telemetry assertions, read the names from both
  `phase_timings_ms` and `phase_counts`. When a phase has a timing and no
  explicit count, infer one occurrence. When neither map has the phase,
  infer zero. A count-only phase can be a counter or a sub-millisecond span.
- For startup profiling, use Git Trace2 event logs to count actual Git
  subprocess starts and group repeated argv. Also sample the parent process:
  repeated child calls can coexist with costly parent-side parsing or database
  work that subprocess counts cannot reveal. Stack-sample counts measure time in
  sampled frames, not invocation counts; keep instrumented traces and timings
  separate from uninstrumented benchmark samples. Enable tracing through the
  child process's `GIT_TRACE2_EVENT`, not repository-local `trace2.eventTarget`,
  which Git ignores. Require nonempty start events and a positive control that
  captures the exact Git command shape the regression intends to forbid.
  Record whether `refs/remotes/origin/HEAD` exists and whether the Git binary
  validation cache is warm. Coordinated pushes use a private Trace2 sink. On a
  disposable local remote, add `GIT_TRACE` and confirm it captures the actual
  `git push` before treating the external trace as a complete call inventory.
  Before batching Git reads, search existing Trace2 assertions for the old
  subcommands and their ref or path arguments. Update affected assertions to
  verify the replacement call and keep the checks for fresh, successful reads.
- If host pressure delays local benchmark builds, reuse the repository's
  hosted test archives for both exact revisions. Verify the same platform
  and build profile, then extract and hash each router and engine pair in
  separate scratch directories. Run both arms on one host.
- In Git filesystem-monitor experiments, stop and verify the monitor for each
  exact owned checkout before removing that checkout, including temporary linked
  worktrees inside timing loops. A shared repository setting can affect several
  checkouts; final cleanup of only the primary directory is insufficient. Keep
  interrupted command receipts separate from completed benchmark results.
