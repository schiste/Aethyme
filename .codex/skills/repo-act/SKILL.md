---
name: repo-act
description: Use after repo-onboarding or Explore when moving from orientation into execution planning, debugging checklists, and validation steps. Skip when only broad repo orientation is needed.
---

# Repo Act: Aethyme

## When to Use

- Load this after repo-onboarding when the next step is execution or validation planning.
- Skip it for broad repo overview questions with no action plan yet.

## Debugging Checklist

- Load repo-onboarding first if the repository or area is unfamiliar.
- Run Aethyme Explore on the user task before broad manual search.
- Verify answer candidates before concluding when trust_policy is not answer-safe.
- Before reporting an emitted setting or guard as missing, inspect its complete
  producer or template, including lines beyond the initial excerpt. A missing
  value in a selected span does not establish that the output omits it.
- Identify the nearest fast test or validation command before editing.
- When adding a typed runtime configuration key, trace the parser,
  certification known-key lists, and templates for that section. Update each
  maintained surface and add regression coverage that the new key and existing
  valid keys are not reported as unknown.
- For implementation and version audits, search production source and maintained
  guides before archived qualification payloads or raw logs. Frozen transcripts
  can match unrelated version strings and overwhelm source results; search them
  separately only when they are the evidence being requested.
- Before declaring a regression missing during issue triage, inspect likely
  test bodies and their assertions, not only test names. An interruption or
  recovery test may already exercise the exact state under a broader name.
- During issue-status audits, treat plan and architecture prose as a claim:
  map each acceptance criterion to current implementation and test assertions
  at the audited commit before marking it absent or complete.
- Before remote fetches, reuse local refs and combine needed refs into one
  fetch with exact refspecs. `broker start` refreshes the session baseline, and
  `broker push` can reuse a successful default-branch fetch for 60 seconds or
  skip it when its remote check proves the branch has not moved; do not add a
  routine duplicate fetch of that branch. Brokered plain `git fetch` defaults
  to `--quiet --no-tags`, but does not limit refs or history.
- Ask for `--filter=blob:none` when the checkout is configured for partial clone
  and the server supports filtering; this fetches commit/tree objects while
  leaving blobs to be retrieved when needed. Use `--depth=1` only in an isolated
  disposable clone when the task needs the tip but no ancestry. Never shallow-
  fetch a shared canonical checkout: shallow boundaries change every session's
  ancestry view. Request full history, blobs, or tags only when the task needs
  them, and state which operation requires the extra data.
- Before extending ancestry-check deadlines, time the exact Git object pairs
  and compare commit-graph coverage with reachable history. Check
  `git rev-parse --is-shallow-repository` first: Git does not use or write commit
  graphs in a shallow repository, and a successful graph-write exit alone is
  not evidence of acceleration. Never shallow-fetch a shared canonical checkout
  to reduce transfer size; shallow boundaries change every session's ancestry
  view. Restore complete history only through authorized coordinated Git, using
  fetch options supported by the installed broker, and verify the repository is
  no longer shallow. If measured graph staleness is causal, refresh derived
  metadata through coordinated Git, repeat the same probes, and then verify the
  native operation succeeds. Configure incremental graph maintenance separately;
  faster raw Git alone does not prove successful cleanup or authorize deletion.
- If `broker start --reuse` rejects a retired checkout as not inside a Git
  repository before restoring its archive, inspect its tombstone and verify the
  exact target is the recorded retired worktree and is not the main checkout.
  On affected versions, `broker start --reuse <exact-path> --allow-main-checkout`
  restores that verified target; do not use this option for an unverified path.
  Check the restored branch and broker session, then follow preparation and sync
  instructions. Preserve the recovery archive and report the CLI defect.
- Inspect caution zones before changing generated or vendored areas.

## Validation Checklist

- If pinned broker preparation refuses a shared preparation-cache root with
  unknown entries, leave the shared cache intact. Create a private directory
  under this session's `scratch_dir` and set `AETHYME_PREPARATION_CACHE_ROOT`
  to that directory for the explicit prepare retry. Check that the retry
  reports `state: current` before using its dependencies.

- To validate a dependency seed, confirm a cache hit in a clean sibling
  checkout and let the frozen install finish. Verify local workspace links,
  then scan generated metadata and executable wrappers for absolute paths to
  the source checkout. Include nested `.bin` directories under pnpm's hidden
  `.pnpm` tree. Direct links can pass while transitive tools still use the
  original checkout.

- Run the workspace `cargo fmt --all --check` before submission. If formatting
  one Rust file directly, use its crate edition; workspace crates may differ.

- For Cargo tests that may spawn Cargo, export `CARGO_TARGET_DIR` to the session
  scratch target so child builds inherit it. A parent `--target-dir` flag alone
  does not propagate. When using prebuilt test binaries, verify they match the
  candidate and set `AETHYME_TESTKIT_PREBUILT_BINS=1` to avoid nested builds.

- When validating an exact commit from a `git archive`, include the tracked
  files that Rust crates embed outside `packages/aethyme/rust` with
  `include_str!` or `include_bytes!`. Archive both `packages/aethyme` and
  `packages/aethyme-eval` unless a checked inventory proves a smaller set
  sufficient: a narrow archive can build the CLI but fail to compile broker
  tests that embed docs or eval fixtures. Keep the archive and Cargo target
  under the session's recorded `scratch_dir`.

- For `release_contract` after building the release router and engine, run
  from the Rust workspace with `AETHYME_RELEASE_BINARY_DIR="$PWD/target/debug"`
  so the version check reuses those binaries instead of rebuilding them.
  Verify both binaries match the candidate version and, when release commit
  metadata is required, the exact source commit; do not reuse stale artifacts.

- If the broker cannot allocate a disposable Playground because the temporary
  volume is below its recovery reserve, put the fixture roots on a volume with
  sufficient headroom and smoke-test session creation there. Keep all arms on
  the same volume. On macOS, a short temporary symlink to that directory can
  keep a compiler cache's Unix socket within the platform path limit.
  If the shared cache daemon still uses a retired session's temp path,
  set `RUSTC_WRAPPER=` for the isolated build and leave the daemon running.
  Pass the resolved directory to Codex sandboxed trials because the workspace
  sandbox rejects symlinked writable roots.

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

- When changing a retention default, inspect fixtures that inherit the default
  as well as tests with explicit overrides. Update their age assumptions and
  reference documentation; exercise retention and expiry on both sides of the
  new window. Distinguish automatic grace from explicit reviewed cleanup, and
  report live policy overrides separately from an unreleased code default.
- For graph producer test fixtures, use private repositories or clones with
  independent Git metadata. Canonical graph writes intentionally refuse linked
  worktrees and broker-managed repositories; do not bypass that guard.
- For graph-backed fast paths, distinguish file parsing coverage from relationship
  resolution. Inspect per-language use evidence and unresolved calls and imports;
  missing or unresolved evidence cannot prove disjointness. Observed counts alone
  do not certify relationship completeness.
- For graph consumer changes, include a real producer-to-materialization-to-query
  fixture alongside hand-built store tests. Verify relationship endpoints resolve
  to the expected typed nodes, and move persisted fragments to a differently
  named checkout before materialization. Overlay identities can depend on the
  current checkout name while fragment identities retain the indexing name.
  Invalidate derived caches when correcting their persisted semantic projection.
  When adding finer-grained nodes to an existing collection, audit every
  consumer's granularity: file counts, overview ranking, excerpts and file
  diagnostics must not count each key or section as another physical file.
  Add a regression comparing file-level behavior with those extra nodes removed.
- For commands protected by repository-relative artifact claims, verify that
  the named session owns the checkout and the generator runs at its root. Test
  nested-directory and wrong-worktree refusals before dispatch; a normalized
  resource key alone cannot align a child command's relative output paths.
- Git configuration values such as `remote.*.uploadpack` and `core.sshCommand`
  contain shell commands. Quote embedded executable paths for that shell,
  separately from the argv used to set the value. Exercise transport fixtures
  under paths containing spaces and apostrophes, even when CI paths are simple.
  After a quoting failure, audit sibling transport command setters before
  starting another CI or local qualification cycle.
- For broker CLI fixtures, isolate host state, host cache, preparation cache,
  and worktree placement for both the library broker and its CLI children.
  Use `common::open_fixture_broker` and `common::broker_cli_for_fixture` together;
  shared host recovery and inventory can consume timing budgets or alter host state.
  For whole-workspace runs, avoid global `AETHYME_HOST_STATE_DIR`,
  `AETHYME_HOST_CACHE_DIR`, and `AETHYME_PREPARATION_CACHE_ROOT` overrides:
  they can conflict with explicit fixture storage. Isolate with temporary XDG
  state and cache directories, and reproduce failures with the same environment.
- Declare new registry requirements in `[workspace.dependencies]` and inherit
  them from crates with `workspace = true`; run the workspace dependency contract.
- Cargo integration tests can replace a previously built CLI artifact. Record
  binary hashes before and after tests; matching source revisions alone do not
  prove that the bytes stayed unchanged. Qualify the exact artifacts selected
  for deployment separately from test-built outputs.
- When local compilation is deferred, verify API visibility from the test
  crate, receiver mutability, helper return types and asserted field definitions
  before adding regressions. Integration tests cannot call crate-private APIs.
  Preserve optional-value types in assertions; a compile failure supplies no
  runtime test evidence and needlessly repeats the remote validation cycle.
- Before moving broker Git reads to worker threads, trace thread-local Git
  deadlines, environment isolation and timeout reporting. Preserve these
  safeguards and their caller-visible effects across threads; otherwise retain
  sequential execution and optimize another part of the path.
- For Rust compile review, trace the actual `mod` declarations, including
  `#[path]`, and item visibility from each use site; filenames alone do not
  establish module namespaces or sibling access.
- Check newly emitted next-action commands against the public CLI resolver,
  including product diagnostics, harness argv, and mirrored skills. Internal
  broker help can contain legacy spellings that are rewritten at the public
  boundary. Audit the whole changed batch after a spelling failure; fixing
  the first reported caller does not establish that other scan groups pass.
- When adding a public broker verb, update its resolver and dispatch, canonical
  CLI reference, help snapshots, and deprecated-spelling caller coverage
  together. That scanner also checks documentation, so a valid new verb can be
  rejected as legacy when its current-spelling allow-list is stale; cover the
  new spelling and its existing alias in the focused test.
- Validate a command's complete action, arity, and required confirmation before
  opening broker state or scanning host or worktree inventories. Add a CLI
  regression that checks the structured refusal and confirms no repository or
  host state or review snapshot was created; isolate optional telemetry so it
  cannot invalidate that boundary check.
- Before committing a substantive change, use colon-terminated section headings (`Problem:`, `Decision:`, `Rationale:`, `Validation:`) and require `aethyme repo lint-commit-message <file>` to report `Valid: yes`; the linter does not recognize bare headings.
- For broker SQLite legacy-migration fixtures, restrict schema-downgrade
  helpers to disposable fixtures and refuse to drop later-schema authority
  tables that contain rows. Remove empty later-schema objects before lowering
  the version marker. Seed constraint-valid legacy authority rows in refusal
  tests, since empty authority tables can classify as fresh.
- When hardening SQLite filesystem checks on POSIX, account for process-owned
  locks: closing another descriptor for the same inode can release a live
  connection's locks, including on a refusal path. Preserve no-follow and
  metadata checks; verify lock preservation with a separate conflicting writer.
  A successful integrity check alone does not establish safe descriptor lifetime.
- Before standalone `rustfmt` or `rustc` validation, resolve the owning
  crate's Cargo edition, including workspace inheritance, and pass that edition.
  Formatting rules vary by edition even when the source compiles in both; a
  successful check with a guessed edition can fail workspace CI.
  When adding a Rust module, include its parent declaration file in formatting
  validation: formatting only the new file misses reordered `mod` declarations.
  For scoped checks, use `--config skip_children=true` on the parent; retain
  the repository's required formatting check before publishing.
- New broker modules also affect repository-wide checks beyond their feature
  tests. Include the testkit's `broker_discarded_results` and `docs_hygiene`
  targets; report or propagate failures rather than raising discard baselines,
  and date new maintained docs. Added CLI verbs need reviewed help snapshots
  and the CLI's `help_snapshots` target, even when command-specific tests pass.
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
- When adding non-Rust controls to a fast lane, verify that mixed and full
  changes also execute them. Test positive fast-lane and negative/full-lane
  classification cases; a green Rust suite does not establish that the
  non-Rust controls ran. Keep the lane conditions exclusive so the full path
  does not repeat the fast validator and its extra tooling. When changing CI
  workflow steps, inspect the Rust CI-contract tests alongside the shell
  classifier tests and keep both aligned.
- For broker performance fixtures, command success is not enough: assert the
  intended production profile with its recorded operation/profile witness and
  verify the exact expected effects. A successful broad fallback is a
  different scenario, not evidence for a narrow-path optimization. Validate
  semantic results and source, binary, and fixture provenance before comparing
  timings; unsupported or mismatched profiles, incomplete output, and missing
  witnesses are unavailable samples, never eligible timings.
- When investigating Git worktreeConfig migration, stage config.worktree files
  with explicit config --file paths before enabling the extension. Before enable,
  config --worktree can write shared local config in a single checkout; installed
  clients refuse it when multiple worktrees exist. Verify both cases.
  Verify primary and existing linked checkouts at each interruption checkpoint,
  including explicit core.worktree and a bare primary; keep new session settings
  isolated and distinguish quiescent byte rollback from safe live migration.
  Stage core.repositoryformatversion=1 with the extension when relying on
  unknown-extension refusal, and verify refusal plus exact-byte restoration.
  A probe with a current client does not qualify an actual unsupported client;
  test the real older executable separately, never a substituted version string.
- For Git ref-backend benchmarks, compare both loose and packed files-backend
  refs with reftable at matching counts. Record actual ref layout and shared
  object history; the backend name alone does not define a fair baseline.
- In promoted-history fixtures, separate source-content preservation,
  all-parent reachability and first-parent candidate enumeration. Promotion
  may rewrite source ancestry; verify the exact expected tree and record both
  commit sets rather than assuming a merge topology from a commit subject.
  Retain those checks with the measurement provenance.
- When auditing delivery, treat `pull_request_milestones.merged_at` as a
  cached observation. Cross-check the same repository and PR numbers against
  provider records or a pinned default-branch history with a known merge
  convention. Report the cutoff, matches, discrepancies and unknowns. A missing
  timestamp or an unmatched commit subject cannot establish an unmerged PR.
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
- When combining Git identity queries, preserve checkout-context checks.
  `--git-common-dir` succeeds in bare repositories too; require an explicit
  true `--is-inside-work-tree` result when checkout evidence is needed. Compare
  main, nested and linked worktrees, and test bare and unavailable contexts
  before removing a separate discovery call.
- For concurrency-ordering regressions, exercise the real entrypoint and
  synchronize on an explicit test hook at the protected boundary. Assert the
  competing operation's state there; do not infer lock order from sleeps or
  timeouts, or simulate only one side of the race.
- In nonblocking readiness readers, distinguish available bytes from
  `WouldBlock`: wait only after `WouldBlock`, and drain buffered input without
  a polling sleep after every byte. Assert injected wait-callback counts for
  buffered reads, retries and expired deadlines; measure elapsed gains with a
  rebuilt pair in a separate uninstrumented Playground run.

- For bounded searches that stop on success, charge the base work and actual
  batches rather than rejecting the complete hypothetical search window.
  Exercise an early exact match whose full window exceeds the budget, and a
  partially searched window that exhausts it. Exhaustion must remain unknown,
  never a negative or a successful cleanup proof; keep independent type/mode
  checks and advance any cached search-profile version when behavior changes.

- For deadline-bounded cleanup, separate candidate discovery from the
  assertion that partial work completed. One short wall-clock budget may expire
  during discovery. Use a deterministic deadline seam to prove partial progress
  and a seeded persisted marker to test fresh-process resume; assert the marker
  before invoking the resume path.
- In a deadline-bounded loop, recheck the monotonic deadline after every
  callback or heartbeat and before accepting a result. That work can consume the
  remaining budget even when the loop checked immediately beforehand; test this
  with an injected callback that runs past the deadline.

- When tightening cleanup policy, inspect durable recovery intents and retry
  paths created under older policies. Revalidate their saved deletion permissions
  under the current policy, fail closed on missing evidence, and exercise an old
  intent through the real recovery entrypoint with user data that must survive.

- For whole-checkout cleanup, finish canonical grouping of every retained row
  and build complete live-path evidence before scheduling. Rotate a durable
  cursor across complete cohorts before per-cohort Git, witness and ownership
  proofs; never let a partial cohort authorize removal. Keep exact closed-set
  and fresh apply-time proofs. State that grouping remains O(history), and that
  one database or filesystem operation can exceed a wall-clock budget.

- When bounding cleanup over session history, page candidate records before
  decoding them and check the deadline before fetching another page. Keep live
  protection complete and preserve recovery authority for owners outside the
  current page. Exercise the production sweep with an expired deadline and
  invalid metadata on a later page; keep corruption fixtures within database
  constraints so they reach the intended read path. Inspect background pressure
  sampling too: a bounded foreground loop can still leave eager worker reads.
  For cleanup regressions, inspect an immutable snapshot of the exact tested
  commit, seed terminal rows with database-valid raw states, and exercise more
  eligible groups than one page or pass can cover. Assert durable cursor or
  high-water progress and retain exact no-removal and ownership assertions;
  counts or activity timestamps alone do not prove discovery progress. If a
  fresh guard preempts the expected refusal, update that reason only after
  tracing the guard, without weakening the safety assertions.

- When a managed output is also an input to generated context or freshness
  digests, update it before deriving those artifacts. Verify first deployment
  and an unchanged repeat; a second-run rewrite can reveal incorrect ordering.
- After `aethyme deploy`, review the full skill-file diff before committing:
  deployment can replace repository-specific lessons while freshness checks
  still pass. For files classified as customized by `aethyme upgrade plan`, use
  an explicit `preserve` or `merge` resolution when available; otherwise restore
  the intended content and inspect the resulting diff. Verify the deployed text
  and mirrored-skill parity; never commit a template overwrite blindly.
- If generated policy verification fails but an upgrade plan reports no schema
  migration, review `aethyme broker status readiness plan --diff` with explicit
  resolutions instead. Check the complete proposed diff and active-session and
  lease blockers before applying its exact digest; do not force past them.
- Keep matching `.claude/skills` and `.codex/skills` files byte-identical when
  editing a mirrored skill; compare the files locally and run the focused
  `skill_surface_parity::claude_and_codex_skill_trees_stay_byte_identical`
  test on the exact release candidate before tagging. The fast release gates
  do not execute this workspace test; also verify GitHub build CI on the
  candidate head.
- Before adding broker-owned persistent sidecars, verify each generated path
  matches `runtime_paths.rs` and the standard runtime `.gitignore` prefix. Add
  a regression from the path producer to the runtime-path classifier; keep
  private-file checks strict if an ignore mismatch is found.
- Keep local push and pre-merge checks light: use formatting and whitespace
  checks locally, and run Rust compilation and the full test suite in GitHub build
  CI. Do not start a local compiler to work around an old broker gate; verify the
  exact GitHub commit and report pending remote build results honestly.
- Choose focused GitHub Cargo checks by compilation target as well as test name.
  A name filter selects cases at runtime; for a unit test, add `--lib` to avoid
  launching unrelated integration-test binaries. `--lib` still compiles the full
  unit-test target. Retain the remaining coverage as pending qualification.
  A resource-stopped compile provides no test result.
- If CI cancels older runs on push, retain useful in-progress workspace test
  results before pushing a formatting or diagnostic follow-up. Commit the
  correction locally while waiting; cancel early when the run is no longer
  useful. Qualify the final head separately and label evidence by its source head.
  If a completed job's log is unavailable through the workflow view, fetch
  `repos/<owner>/<repo>/actions/jobs/<job-id>/logs` with `gh api` while other
  jobs continue. Capture raw output to a file and strip control sequences before
  display. If gh refuses escape bytes, use `--allow-escape-sequences` only for
  that file capture.
- For formatter failures, use the complete formatter output or, when available,
  a CI-generated patch bound to the exact head. Do not reconstruct edits from
  truncated excerpts or treat `git diff --check` as formatter validation; during
  a local-check pause, use that remote evidence and rerun remote checks on the
  corrected head.
- When reusing a CI build cache, compare the producer and consumer fingerprints,
  including toolchain, lockfiles and environment variables, then confirm the log
  shows a cache restore. Inspect the pinned action's defaults and effective
  artifact policy too: a dependency-only hit does not prove workspace crates or
  executables were restored. Record archive size and restore, compile and total
  job durations before claiming a gain; a matching shared key alone is insufficient.
- For package-manager cache growth, inspect the effective store path from the
  package manager's install metadata and compare its filesystem with the
  worktree's. A shared configured path can still cause per-worktree copies when
  the store is on another filesystem; pnpm documents this for `storeDir` and
  `packageImportMethod` in its [v10 settings](https://github.com/pnpm/pnpm.io/blob/main/versioned_docs/version-10.x/settings.md).
- When substituting a prebuilt Rust test binary for Cargo or nextest, inspect the
  effective workspace `.cargo/config.toml [env]`, selected
  `packages/aethyme/rust/.config/nextest.toml` profile and `test-like-ci.sh`
  setup. Recreate the environment and harness settings required by the selected
  tests; here, `AETHYME_TRUST_NONINTERACTIVE_FOR_TESTS` and
  `AETHYME_TEST_AVAILABLE_BYTES` control synthetic fixture trust and headroom.
  Apply these test-only values to the test process and its fixture subprocesses
  only, never to production smoke or rollout commands; trust tests may deliberately
  remove the trust escape. If direct execution fails with harness settings absent,
  restore them and rerun before calling the behavior a product defect; otherwise
  classify the direct run as non-equivalent.
- Before optimizing a release workflow's version-contract test, trace its child
  binary helper: a test helper can invoke a Cargo binary build and compile a
  second debug copy before the shipping release build. When the workflow already
  produces the exact target binaries, point only that contract test at the
  profile/target output directory and fail closed if either artifact is missing.
  Preserve the version/source assertions and downstream packaging/signature
  gates; leave generic testkit fallback behavior unchanged.
- With user authorization, the existing `oss-ci.yml` workflow can be dispatched
  through `aethyme broker advanced gh` against the exact session branch to run
  its workspace suite. Check the run's head SHA, job conclusions and targeted
  test coverage; the PR cross-process contract check alone only builds its
  checker. Remote CI does not replace required local preparation or `broker
  submit`, and a changed gate policy still requires its prescribed trust review.
- Treat full-repository static audits as validation work during a local build
  pause; route them to remote checks instead of running them locally. A prebuilt
  executable can still consume substantial CPU across bulk imports and scans.
- Smoke-test each binary against its own CLI contract. Run read-only probes
  outside a Git checkout with isolated home/state; preserve an unsupported
  command as a failed probe instead of treating it as a successful smoke check.
- For read-only GitHub status/check inspection, use `gh --repo` directly without
  opening a broker session. Isolate source research in its task worktree and
  independent reviews in their own read-only snapshot; sessions are for edits.
- A completed GitHub job can have logs while its workflow is still running.
  If `gh run view --log-failed` refuses for that reason, fetch the completed
  job's logs endpoint directly. Capture stdout, stderr and exit status; an empty
  file after an error is not an empty log. If `gh api` rejects escape sequences,
  use `--allow-escape-sequences` only into a retained raw file and strip control
  sequences before displaying a projection. In check rollups, distinguish old
  failures from refreshed attempts using the latest start time per check name;
  verify current required checks again before merging.
- For changed-path tree comparisons, pass each path as a separate argument; use
  NUL-delimited transport when paths need to cross a file boundary. A newline-
  joined list passed as one quoted pathspec can silently match no files. Retain
  the executed argv, exit status, stdout and stderr, and require a positive
  control that detects a known changed path before treating empty diff output
  as equality.
- For routine broker status checks, prefer `aethyme broker status
  --json` (compact); capture `status --full --json` only when its additional detail is needed.
  Retain complete stdout and stderr before parsing exact session IDs and
  structured advice fields such as `advice.categories[].severity` and `.commands`. Never infer absence
  from truncated output or suppressed stderr.
- When bounding subprocess output, audit every consumer for parsing or evidence
  use. Keep draining after the cap, expose an explicit truncation signal, and
  refuse to treat a valid-looking prefix as a complete listing or proof.
  Preserve the provider exit status and test both the cap boundary and a
  syntactically valid truncated prefix. For command-specific field protocols,
  capture one bounded sample from the exact argv and test its real framing and
  context fields alongside malformed and truncated fixtures.
- Before writing a broker PR body, use the canonical PR-template Contract
  checkbox (for example, `- [x] **none**`) so the decision is explicit and
  matches the template. The current parser also recognizes a plain
  `Contract decision: <label>` line in PR bodies and commit messages; the key
  must start the line after whitespace. Broker submission preflight reads
  pending session commit messages, not the PR body: record the decision in a
  session commit as `Contract decision: <label>` before submitting. A `none`
  decision for a tracked removal also needs a `Contract justification:` of at
  least 24 characters. If CI reports an undeclared decision,
  inspect its exact captured body and `Looked in` output before diagnosing a
  formatting problem.
  Prepare the exact body file. When local validation is allowed, run the pinned
  CLI's `broker check-contract --base <exact-base> --pr-body <file>`
  from that PR's worktree. Resolve `<exact-base>` with `git merge-base` between
  the verified target-branch SHA and the reviewed PR HEAD, matching the contract
  workflow. A two-dot comparison with the latest target tree can misclassify
  target-only changes as removals when the PR is behind. Record both SHAs and
  recompute after syncing. Verify HEAD matches the reviewed source and retain
  the result before publication. The body path and base do not select a worktree.
  During a local-check pause, use the
  PR's remote contract check instead of running it locally. Review each refusal;
  use a `Contract justification:` of at least 24 characters
  only for a verified false-positive, while preserving the actual retirement
  label. Confirm the actual verdict is `none` or every reported symbol has an
  accurate contract decision; exit status or help output alone is not evidence.
  Retain the local result before the public body write.
- For tests that create broker worktrees, configure a fixture-owned worktree root
  outside the temporary repository (for example, a sibling under the fixture
  TempDir); create that root before the first broker child and pass it explicitly
  to CLI children too. Assert the precondition at the real fixture entrypoint,
  before subprocess dispatch; configuring a path does not create its directory.
  For linked-worktree fixtures, resolve Git-owned paths with
  `git rev-parse --path-format=absolute --git-path <path>` rather than appending
  paths to `--absolute-git-dir`: shared `info/exclude` lives in the common
  directory. Verify intended ignored content with
  `git check-ignore --quiet --no-index -- <path>` before exercising cleanup;
  a setup failure or merely untracked file cannot prove ignored-file retention.
  An inherited
  `AETHYME_WORKTREE_ROOT` can otherwise place worktrees outside the fixture and
  leave stale Git pointers after teardown. The environment override is a
  container: create it before startup, leaving its per-repository child absent
  so fresh binding can create it. For storage-preparation tests
  that require broker placement ownership, use `start --task ... --json`
  to create a managed worktree. Read `worktree_placement.root`,
  canonicalize it and the returned worktree path, assert containment, and
  check `.aethyme-worktree-root.json` at the placement root. Derive cache
  paths from the returned `worktree_path`. `start --adopt` reuses an
  existing checkout and does not create that placement marker; do not
  synthesize it in the fixture. Assert paths and cleanup; avoid
  process-wide environment mutation in parallel tests. Filtering
  `std::env::vars_os()` and passing the result to `Command::envs` does not
  clear inherited `GIT_*` variables; it only adds or overrides values. For
  isolated Git subprocesses, call `env_remove` for inherited `GIT_*` names,
  preserve unrelated variables such as `PATH`, then set the fixture's intended
  author/committer values. For Git-backed fixtures that generate managed files
  before staging, set fixture-owned `HOME`, empty `GIT_CONFIG_GLOBAL` and
  `GIT_CONFIG_NOSYSTEM=1` on setup children that access Git before initial
  deployment and `git add`; a host `core.excludesFile` can hide generated files
  from `git add -A`. If a broker CLI rejects fixture-owned `GIT_CONFIG_*`
  selectors during preflight, remove them only from that CLI invocation and
  restore the same isolation inside a fixture-owned PATH `git` proxy that
  executes the pinned Git binary. Keep the proxy and PATH scoped to that
  invocation; never mutate a shared runner environment in concurrent tests.
  Do not compensate with fixture ignore rules or force-adds. For byte-for-byte
  Git fixture snapshots, disable automatic maintenance during setup with
  command-local `maintenance.auto=false` and `gc.auto=0`; an asynchronously
  removed maintenance lock can otherwise look like a product write. Preserve
  the complete snapshot assertion rather than excluding Git lock paths. If a fixture PATH
  excludes real provider binaries,
  retain required CLI dependencies: install a prevalidated Git executable beside
  the fake provider instead of removing Git and failing before provider startup.
  Treat `core.sshCommand` as shell syntax: quote fixture executable paths for
  POSIX shell and exercise a temporary root containing spaces and apostrophes.
  For tests scoped to artifact caches or reclaim, set
  `[cleanup] auto_remove = false` explicitly and
  keep it enabled in whole-checkout cleanup tests. A real offline `origin` can
  make a clean branch legitimately eligible for whole-checkout cleanup; do not
  rely on a missing remote ref to preserve the fixture. Reproduce the exact CLI
  sequence and assert the checkout's provenance/policy preconditions before
  changing tracked fixtures.
  Supply fixture-owned host state, cache, and coordination database when opening
  the broker, before startup maintenance. Post-open setters cannot isolate work
  the constructor has already performed.
  Keep that storage owner alive for the whole fixture, including every broker
  drop/reopen; dropping one broker handle must not delete session checkouts.
  For a CLI launched from another directory or a session checkout, derive
  isolation paths from the owning repository fixture and set its working
  directory separately. Initialize Git before deriving paths under its metadata:
  a helper called before initialization may select a different fallback directory.
  Complete fixture branch/ref setup before opening the broker whenever
  possible: its live default database may be .aethyme/broker.db, and a later
  git add -A can commit it. Before any post-open branch switch, assert the
  database and WAL paths are absent from git ls-files; stage exact fixture
  paths so a checkout cannot unlink a live SQLite database.
- In shell shims that branch on a child process's working directory, inspect it
  with `pwd -P` and compare it with an explicitly passed canonical fixture path.
  Rust `Command::current_dir` changes the child's directory without rewriting
  inherited `$PWD`, which can otherwise misclassify calls that operate on another
  repository.
- When exercising no-follow storage paths, canonicalize the fixture-owned
  temporary root before deriving its database and cache paths. Platform aliases
  such as macOS `/var` must not turn a valid fixture into a symlink traversal;
  keep the production no-follow check intact.
  Scope stricter private-runtime opens explicitly to that runtime; preserve
  existing shared-store path semantics unless changing that contract is intended.
  Run predecessor path tests as well as the new runtime's refusal cases.
- Give background-writer tests an independent, fixture-owned stop condition
  and a finite write limit. Deliberately breaking production cleanup must not
  leave the test itself writing indefinitely after an assertion fails.
- Before mutating source or spawning children, freeze and verify the complete
  helper closure against its pins and preflight required process-control
  capabilities in the actual interpreter at every spawn entrypoint. For owned
  groups, retain the leader unreaped through bounded TERM/KILL cleanup, probe
  non-zombie members, reap once, then probe final group absence; never signal
  the group after reaping. A TERM/KILL error can be discharged only after the
  leader is reaped and a successful final probe proves group absence; EPERM
  itself never proves absence. Refuse when ownership or capabilities are unknown.
  Test early leader exits with open and closed pipes, setup and monitoring
  exceptions, and finite deadlines for every synthetic process. Original group
  absence proves only that group's absence; it says nothing about escaped or
  detached descendants.
- When verifying mutable file inputs, open with no-follow and nonblocking flags
  before checking the descriptor is a regular file. A path replaced with a FIFO
  can block an ordinary read-only open before the type check. Verify bounded,
  stable bytes through that same descriptor; include a finite FIFO refusal
  control that cannot start the expensive work.
- Recheck a long-lived controller's compatibility after acquiring a mutation
  lock; an open-time check can go stale during the wait. State the transition
  protocol separately: this check does not serialize migrations or protect
  clients that predate it. Exercise the real mutation entrypoint with a
  deterministic floor change at the lock boundary and assert data preservation.
- Before adding strict validation or recovery for persisted data, inspect every
  production writer and test its exact serialized bytes. Accept only known
  producer encodings, and bind the exact observed bytes across plan/apply when
  an operator confirmation spans invocations; test re-encoding drift and
  rollback after the write-side recheck.
- For recovery code that returns private control material, distinguish request
  identity from caller authority. Keep recovery internal until a durable journal
  and recovery lock bind ownership; public inventory must not confer token
  recovery authority. Read grant identity, state, allocations and retaining holds
  from one database snapshot.
- For recovery fixtures, exercise the production entry point that persists the
  recovery intent, assert that the intent exists, and only then simulate the
  interruption. An option that skips cleanup or a hand-seeded event does not
  test the producer-to-consumer path.
- For bounded persistent writers, bound scratch-file count across repeated
  interruptions as well as each file's bytes. Exercise the real publication
  boundary, preserve the previous record, and verify safe resume and writer
  contention. Prefer serialized fixed scratch ownership over accumulating names;
  never recover by deleting unrelated files matching a prefix.
- For storage ownership and reclamation changes, test replacement of a root and
  its origin at the same pathname, both before admission and before recording.
  A canonical path locates an object; it does not prove the object or filesystem
  is unchanged. Refusal must preserve the previous identity record and data.
- Before pruning a shared cache, prove that consumer discovery covers the
  cache's entire namespace. A bound repository root proves ownership, not all
  consumers; other repositories and same-origin clones may share cache keys.
  Without complete coverage, retain generic entries and unproven retired stores,
  while allowing independently witnessed rotation recovery under its existing
  identity and lease checks. Track recovery completion separately from consumer
  deferral so safe recovery can settle without claiming pruning completed.
- For session-worktree cleanup, treat creation provenance separately from current
  adoption records. Require a retained `Spawned` session as owner, exclude rows
  marked `Cleaned` because the path may have been reused, and recheck that row
  plus Git/root ownership at apply. A path, branch, root marker, or common Git
  directory can be recreated in the same repository; persist a creator-time
  worktree/admin-directory identity with the spawned row and compare it at
  selection and apply. Never infer missing identity for legacy or adopted
  rows. Cover spawn→close→adopt→close, adopted-only history, and same-path,
  same-branch replacements both within the same repository and from another
  repository.
- Carry the selected worktree-root layout through planning, attribution, and
  apply. A `LibraryOverride` with no `root_container` is a direct repository
  root: inventory that root itself, not its children as keyed repositories.
  Test direct-root and keyed-container layouts, preserving existing keyed
  confirmation digests. In CLI fixtures, derive the actual bound root from
  `advanced worktree-root --json`'s `preferred_root` or the parent of a
  worktree the CLI created; do not assume the configured root or
  `root_container` is the directory a command scans. Reclaim review snapshots
  are saved under the bound root. When an operation should preserve the
  binding, compare stable identity fields, not transient availability
  diagnostics.
- When building a filesystem inventory, treat directory-iteration, metadata,
  and required-measurement errors as incomplete. Do not silently skip unknown
  entries or substitute zero for a failed measurement; keep partial findings
  useful for diagnosis, but do not use them as complete evidence downstream.
  Checkpoint completed roots during long multi-root scans. A root can disappear
  after discovery: record that as incomplete and continue without discarding
  earlier totals. Exercise a missing-root control before a long live scan.
- Keep authoritative frozen plans, validation helpers, inputs and receipts on
  durable storage before execution; use temporary directories for scratch only.
  Before a long validation, choose a unique durable output directory outside
  frozen input or proposal bundles and preflight that its parent can accept
  output with an exclusive-create canary that is then removed. Refuse before
  expensive work if the preflight fails; never chmod or unfreeze prior evidence
  to make it writable. After a reboot, mark missing evidence interrupted or
  unavailable. Recorded hashes do not recover missing bytes or recreate a trust
  record. Before expensive runs, preflight serialization of the complete final
  source and provenance snapshot against receipt limits; place large inventories
  in bounded, hashed sidecars.
- Preserve the complete outer `broker advanced resources run <request> -- ...`
  invocation for supervised native checks, bound to the frozen resource request.
  The helper must refuse before resource probes or Cargo when the host lease ID
  or generation is absent or malformed, and record both
  in its result. A local Cargo lock and headroom monitor do not prove host
  admission. Exercise the missing-lease refusal without starting Cargo.
- Before an expensive run, invoke the exact frozen helper entrypoint in its
  plan and offline-control modes. Require nonempty parsed output with the
  expected identity, schedule and zero-Cargo result; exit zero alone can hide a
  missing entrypoint. Bind redundant manifest fields to the same final bytes.
- Before sealing a validation packet, require every input referenced by its
  plan, argv, or README to exist and match its pinned hash; hashing only the
  files that happen to be present can silently bless an incomplete packet.
  Recheck every required path after copying the packet to durable storage.
  Before freezing execution argv, check it against the actual helper parser
  and environment allowlist; do not pass defaults already fixed by the runner as
  caller overrides. Successful plan or intent generation alone does not prove
  that execution accepts the same argv.
- Give each validation attempt, including failed setup and guard-removal runs,
  unique log and manifest paths. Check which filenames the delegated monitor
  owns; store caller summaries under distinct names instead of overwriting or
  exclusively creating those monitor outputs. Preserve earlier outputs before retrying.
  If the helper exclusively creates its output root, preflight its parent with a
  removable canary and leave the output root absent; do not precreate it.
  Freeze source for each invocation and record the exact head and dirty-state
  hashes before and after it. If relevant source changes during a run, retain
  that run as diagnostic evidence and rerun the committed source.
- Treat frozen source and review artifacts as immutable. When source changes
  after an artifact is bound to a published hash, keep the earlier artifact
  intact and create a new version bound to the new exact hashes.
- For disk-growth investigations, separate file-size totals, path allocation,
  and filesystem free space. Shared extents and hardlinks can make summed
  per-worktree sizes overstate physical use. Preserve scan completion status;
  never present a partial walk as full-volume accounting. Measure free space
  before and after authorized cleanup, and record concurrent writers rather
  than claiming removed file sizes are physical bytes freed.
- For broker worktree storage audits, retain bounded per-worktree records with
  exact repository identity, path, and first-registration time alongside
  aggregates. Join cleanup evidence by repository identity and exact path;
  session IDs are only unique within a repository. Keep reported file bytes,
  summed path allocation, deduplicated physical allocation, and observed
  volume-free-space change distinct. Registration time does not establish
  worktree creation or preparation time.
- For guard-removal controls that mutate source in place, reject sources with
  multiple links. Before the first write, create an exclusive no-follow backup,
  fsync and read it back to verify the exact original bytes, then create and
  fsync an exclusive recovery-intent record. Sync the run directory and its
  parent when newly created. After mutation, restore exact bytes, verify the
  source hash, and refresh the owned source file's mtime before the restored
  positive Cargo run; a `cp -p` restore can otherwise reuse mutation output. If
  restoration cannot be proven, retain the lock and backup and report cleanup
  as unknown. SIGKILL or power loss may require manual recovery.
  Bound mutation readback and restoration by the larger of the exact original
  and mutant byte lengths plus one byte. Before touching source, exercise the
  actual mutation and restoration on scratch files seeded with pinned source bytes;
  equal-sized toy replacements cannot validate a size-changing mutation.
- Treat recovery archive verification and checkout removal as separate outcomes.
  A successful command can return `worktree_removed: false`; inspect its
  `cleanup_error`, preserve the archive path, and verify the exact checkout is
  absent before counting a removal. A stale-plan refusal requires fresh review,
  never a forced retry.
- For recovery-plan adapters, derive comparison rules from the pinned producer's
  authorization contract. Require the digest, preserved content, repository and
  checkout identity, policy, and reviewed archive destination to remain exact.
  Allow only explicitly documented mutable evidence fields to advance; keep
  complete original and fresh snapshots. Exercise evidence advancement and
  refusal of changed protected fields in both preflight and outcome checks.
- When recording cleanup results, validate the pinned progress record and exact
  removed set before updating progress. Hold the progress lock through an atomic
  replacement, directory sync, and readback; publish the verification proof only
  after that commit, bound to its digest. If proof publication then fails,
  reconcile the committed record instead of repeating the deletion.
- For cleanup plan/apply workflows, capture the environment from the actual
  planning and apply subprocesses; do not reconstruct it later. Resolve
  `AETHYME_WORKTREE_ROOT` as the parent container plus the broker's repository
  ID, and require the resolved broker root to match the plan root before apply.
  If they differ, stop and create a fresh plan from the captured environment.
- For resumable GC row deletion, recheck current candidate metadata and every
  retention protection inside the same immediate database transaction that
  deletes each bounded batch. A saved journal records prior authorization but
  does not freeze current eligibility; accept missing rows for crash replay only
  after confirming they are absent. Test resume after a public state mutation
  changes a row's protection.
- For GC plans with age-based retention, bind a UTC-day floor anchor separately
  from the exact evaluation timestamp and use it for every age-derived plan
  field or cutoff included in the digest, including gate-cache candidate age
  text and journaled cutoffs. Preserve exact-time behavior for legacy journals
  and keep real current-time liveness and revalidation checks. If a plan can
  rewrite telemetry history, exclude that plan's own metric even when output
  measurement is opted in.
- For runtime rollout and dogfooding, resolve the executable actually selected
  by the agent's inherited PATH and compare its version with the repository
  runtime pointer. Pin the verified executable for later commands and pass the
  same absolute executable plus sibling identity to delegated agents; selecting
  a repository runtime does not rewrite their PATH. Separately verify the actual
  running process image path/build and inspect only a fixed set of known roots
  (CARGO_INSTALL_ROOT/bin, CARGO_HOME/bin, HOME/.cargo/bin, HOME/.local/bin)
  plus the PATH-selected bin directory. Do not recursively scan roots or run
  arbitrary binaries found in alternate roots. A selector change affects future
  opens; a process already running keeps its loaded build. An explicit candidate
  smoke proves that candidate runs; separately verify PATH and running-process
  selection before calling rollout complete.
- After a broker start call returns truncated or ambiguous output, inspect that
  invocation before retrying. Wait on its original tool handle when available,
  then query structured broker status by task or short name. An empty filtered
  result or truncated response is not proof that no session was created; retry
  only after a complete status confirms there is no registered session.
- Synchronize an authorized PR stack from its lowest prerequisite upward.
  Bringing main into a child while its declared base remains stale can expose
  unrelated main commits in that child's PR. After updating each prerequisite,
  align its dependents and inspect every PR's changed-file list and diff against
  its declared base. Verify the exact resulting trees and current-head checks;
  a clean worktree or successful push does not prove the review scope is clean.
- When resolving stacked merges, preserve the stronger assertions from both
  parents. Adapt tests to the merged API; do not replace explicit failure or
  completeness checks with weaker count-only assertions.
- For build-cache identity changes, start with a dependency-free Cargo fixture.
  Verify the embedded identity and Cargo freshness across an unchanged repeat,
  linked-worktree switches, and source advances. Also hold the current source
  identity fixed while adding a sibling worktree and making a sibling-only
  commit; compare Cargo's build-script rerun output. A fixed build-date shim can
  distinguish Git-admin watch invalidation from time-derived build output.
  Inspect actual Cargo build-script output when switching worktrees on a shared
  target: a stale compiled script can be newer than the current source file.
  If that happens, refresh the owned build-script input timestamps and record
  unchanged byte hashes before validation. Refresh the affected crate entrypoint
  too when required to invalidate stale compiled source. Repeat warm probes
  without refreshing inputs between runs.
  Keep production probes and oracles from changing watched inputs: Git dirty
  checks can refresh Cargo-watched index and split-index shared-index mtimes,
  even with optional locks disabled. Trace those paths before and after rather
  than inferring read-only behavior from flags; an isolated index must also
  protect its split-index backing files.
  Use the same isolated-index probes for operator status checks during pinned
  validation; an ordinary Git status command can refresh the watched index.
- When testing configurable duration or deadline selection, put selection behind
  a pure seam and assert defaults, provider classes and explicit overrides
  without sleeping. Test real timeout cleanup separately with a short test-only
  budget; never reduce a production budget just to speed up a test.
- For repeated CI build-script runs, inspect the checkout action's local Git
  config before attributing recompilation to profiles or cache keys. Persisted
  credentials can add `includeIf.*.path` entries that a fail-closed source
  identity probe treats as uncertain. If no authenticated Git operation follows
  checkout, set `persist-credentials: false` and ratchet both every checkout
  declaration and the resulting local config.
- For routine Rust validation, reuse a matching warm target and run one Cargo
  process at a time with `--locked -j1`. Prefer a selected package/binary or
  focused test filter. On a resource-constrained target, use `debug=0` and
  `incremental=0` from the outset; when setting Cargo profile environment
  variables, use booleans such as `CARGO_PROFILE_DEV_INCREMENTAL=false` and
  `CARGO_PROFILE_TEST_INCREMENTAL=false` (`CARGO_INCREMENTAL=0` accepts a
  numeric value). Avoid changing profile settings on a warm target. Expand to
  verbose or workspace-wide runs only when explicitly needed or after a
  focused failure.
- For a slow CLI rebuild, a temporary diagnostic runner can link the already
  built engine library and call its public entrypoint. Record artifact identity
  and compare outputs, but measure the actual release CLI before claiming an
  end-to-end target: a runner can omit startup, routing, and packaging costs.
- For path-identity fixture failures on macOS, inspect the inherited `TMPDIR`
  and its canonical path. Reproduce the exact named cases at the unchanged
  base, then rerun with an existing writable canonical temporary root (for
  example `TMPDIR=/private/tmp`). Preserve both logs and the effective argv;
  a successful environment-only rerun does not classify other failures or
  justify weakening path assertions or marking the full gate passed.
- When a fixture needs raw filename bytes, do not assume Unix APIs mean the host
  filesystem accepts every byte sequence. Keep the portable behavior under test
  on every platform; gate invalid-byte cases to an explicitly supporting target
  or probe that capability. Do not blanket-ignore creation errors or weaken
  production path checks to make an unsupported fixture pass.
- Before a long or frozen Rust inventory, verify each selected
  `--package`/`--test` pair against the owning package's effective Cargo
  targets: the `tests/` defaults and any `[[test]]` or `autotests` settings
  in `Cargo.toml`, and bind the exact lib/bin/test binary identity. A missing
  target is a setup failure; stop before Cargo instead of treating it as a
  product failure or zero-test result.
- For GitHub composite-action changes, run the action itself on a hosted runner
  before merging. Workflow-only `actionlint` can pass while the runner rejects
  the action manifest; composite steps cannot declare `timeout-minutes`, so put
  deadlines and retries on the calling workflow steps.
- Treat release-signing failures as workflow failures, not automatically as
  transient. Inspect the exact failed step and the tag/release asset state
  before retrying. For a Rekor conflict, confirm the pinned signer's released
  conflict handling and security status; exercise signer, bundle conversion,
  and verification commands with fail-closed fakes while preserving identity,
  issuer, and transparency-log checks. Keep intermediate signature files out
  of the published asset directory.
- Before running `shasum -a 256 -c SHA256SUMS`, download every file named
  by that manifest and verify the complete set. A partial set is not a complete
  release check; checksum consistency does not authenticate the manifest or
  signer, so verify the signed manifest and signer identity separately.
- Bound compilation and test execution separately. With `cargo nextest run`,
  use `--build-jobs 1` for Cargo and `--test-threads 1` or `2` for nextest;
  nextest's `-j` aliases test parallelism, so never use it as the Cargo worker
  cap or combine `-j1` with `--test-threads`. Select nextest’s `local` profile.
  For the Cargo test harness use `-- --test-threads=2`. Verify the profile and
  actual argv used by the gate; a configured local profile has no effect when it
  is not selected.
- Run the fastest relevant test command first.
  Check the complete selected test names and a nonzero executed count before
  treating a focused run as evidence. Rust filters match substrings, including
  nested or suffixed module names; prefer `--exact` or explicit `--skip`
  exclusions. Require the expected names and counts, and fail on zero runs,
  missing or unexpected names, or ignored tests outside an explicit allowlist.
  Some harnesses split test-name headers from result lines, including
  interleaved output. Count ordinary and split forms, and use finite parser
  controls that reject ambiguous pairings, missing/unexpected/duplicate names,
  unapproved ignored tests, and summary mismatches.
  Rust module aliases can differ from filenames; a successful build with zero
  matching tests does not validate the change. Automated focused-test runners
  should refuse a successful zero-test result; preserve the process exit
  separately from that validation refusal.
- For changes to externally consumed CLI JSON, select the PR contract decision
  that matches the new surface. Mark added fields as `introduce` and document
  their presence, absence, and empty-value semantics with the serialized schema.
  Derive fixture field paths from the actual serde producer, including
  `flatten`, and verify the complete real CLI JSON response; do not infer wire
  nesting from Rust struct nesting.
- Before merging a qualified PR, inspect `gh pr checks --required` and the
  repository's current merge requirements. Distinguish queued optional
  cache-recording jobs from required checks; retain their pending status without
  imposing an extra merge gate. Investigate any failed substantive check even
  when it is optional, and never bypass a required check. After retargeting a
  stacked PR, verify required jobs actually ran for the current head and base;
  a skipped job from an edited-event filter is not passing validation. Inspect
  workflow triggers and trigger an authorized real run without changing reviewed
  source or inventing a pass.
- For partial delivery, avoid issue-closing keywords immediately before an
  issue reference, even in a negative sentence. After publishing the exact
  body, inspect `closingIssuesReferences`; unfinished issues must not be linked
  for automatic closure. Verify their state again after merging.
- Before publishing a PR body, run the repository's contract checker against
  that exact body and base. Use its literal checkbox syntax (for example,
  `- [x] **none**`), not prose such as `Contract: none`, and verify the checker
  accepts the prepared body.
- When adding a Rust workspace crate, declare its license in the crate manifest
  and check it against the repository’s cargo-deny policy before CI.
- After merging a workspace release into a branch that adds a workspace crate,
  run `cargo metadata --locked` against the merged manifest. A clean textual
  lockfile merge can retain the new crate’s old workspace version; reconcile
  that entry and verify locked resolution before pushing.
- When changing CLI help or flags, update the affected help snapshot and run
  the `help_snapshots` suite before the full broker gate; inspect aliases too.
- Before changing CLI advice commands, trace the public resolver, aliases and
  flag allowlist through to the handler. A handler alone may not describe the
  accepted public spelling. Exercise the emitted command through the real CLI
  entrypoint and run the deprecated-spelling caller ratchet before publication.
- When adding action-specific CLI flags, resolve public aliases, enumerate every
  valid action from the dispatcher and verify each has an explicit allowlist. A missing leaf can
  inherit a union of sibling flags. Test refusal through the public CLI before
  state initialization; test unknown actions separately from recognized leaves.
- Before changing a default CLI display, find existing consumer assertions
  as well as new feature tests. Include safety fences, session attribution,
  waiter/holder relationships, pending operations and help snapshots in the
  focused selection. Test bounded output with explicit omission counts; a
  smaller display must still surface the coordination state callers need.
- For human-facing previews containing repository-derived text, escape terminal
  control characters, including ESC, in content, paths and metadata. Preserve
  newline or tab only when it is intentional display structure, not in data
  fields. Apply byte caps after escaping and label raw-source hashes separately
  from the transformed preview.
- For fake GitHub coordinator fixtures, give the checkout an origin matching the
  requested target, and prefix fixture environment variables with `AETHYME_`:
  the hardened GitHub command drops other unallowlisted variables. Check
  recorded calls and broker receipts as well as the exit status.
- For CLI JSON stream tests, parse complete stdout as one JSON value and
  check child output on the intended stream separately. Include both stdout
  and stderr in subprocess failure assertions: a structured refusal can be
  written to stdout while stderr is empty. A report may retain
  the original command arguments, so searching its serialized text for a child
  marker cannot establish output isolation. Assert command metadata separately.
- For CLI subprocess-count regressions, trace the complete invoked path,
  including contract preflight, human-only rendering, and the operation itself.
  Derive expectations from the exact argv and fixture preconditions; use JSON
  mode when human rendering is outside the behavior under test, and retain an
  intended guard-removal failure plus a restored positive to prove the count
  detects the removed optimization.
- For a production guard that must prevent side effects, test the real entrypoint
  with a fixture command that writes a unique sentinel. Assert the typed refusal
  and sentinel absence, then remove only the call-site guard in a mutation run
  and verify that the sentinel assertion fails. A helper-only test cannot prove
  that the production path invokes the guard.
- For each deliberate guard-removal check, run the same named regression on
  unmodified source, with the deliberate break, and after byte-for-byte
  restoration. Require positive, intended runtime failure, positive; a compile
  failure or a test that also fails without the break does not validate the
  guard. Classify a negative control by the exact selected test, exit status,
  and expected failure message; a custom Rust panic need not contain the
  literal word `assertion`. A passing adjacent suite cannot replace either
  positive run.
  Freeze the intended review snapshot before running mutations, or build it
  from the intended commit and selected patch. Exclude an in-flight deliberate
  mutation from the review snapshot so it is not mistaken for proposed code.
- In Git filesystem-monitor experiments, stop and verify the monitor for each
  exact owned checkout before removing that checkout, including temporary linked
  worktrees inside timing loops. A shared repository setting can affect several
  checkouts; final cleanup of only the primary directory is insufficient. Keep
  interrupted command receipts separate from completed benchmark results.
- Before reclaiming a completed worktree, inspect ignored paths for qualification
  records; a clean Git status does not cover them. Preserve irreplaceable
  reports outside the worktree and build target, verify copied file sizes and
  hashes, and check symlink targets before cleanup. Keep regenerable build
  output separate from the evidence archive. For cache reclamation, test ordinary
  files, reserved-cache name collisions, and non-container roots separately; an
  incomplete liveness inventory must retain cache candidates. On read-only stores,
  use a non-mutating liveness snapshot and never turn ownership or observation
  errors into an empty protection set. Include a real CLI case with both an active
  session and a stored-active session whose derived status needs a transition;
  verify the active candidate stays protected and the read-only command leaves the
  transition row unchanged.
- When making a routine command observation-only, audit callers and tests that
  used it to trigger maintenance or telemetry. Exercise cleanup assertions through
  an explicit refresh or maintenance entrypoint, and separately verify polling
  leaves state unchanged. Preserve the original reclamation and protection checks.
- Check likely entrypoints and impacted callers before finishing.
- Re-run lint/build only after the focused validation passes.
- Document any override-based maintainer note that affected the change plan.

- For macOS MCP listener-verification failures, compare an ephemeral loopback
  listener against host-wide `netstat` and group-scoped `lsof` using counts only;
  check command exit status and stderr without logging connection details. Test
  both the normal and authorized elevated environment: elevation alone does not
  prove `netstat` can see the host socket table. Check that the TCP rows include
  the test listener: a nonempty general listing may contain no TCP sockets.
  An empty or incomplete global listing is unverified, not evidence that all
  listeners are owned; do not replace
  it with group-only `lsof`, which may omit other processes.

## Useful Commands

- `fast_test`: `packages/aethyme/scripts/test-like-ci.sh`
- `full_test`: `packages/aethyme/scripts/test-like-ci.sh --full`
- `focused_build`: `cargo build --locked -j1 --manifest-path packages/aethyme/rust/Cargo.toml --package <package> --bin <binary>`
- `full_workspace_build` (explicit): `cargo build --locked -j1 --manifest-path packages/aethyme/rust/Cargo.toml --workspace`

## Primary Entrypoints

- `cli`: `packages/aethyme/rust/crates/aethyme-cli/src/main.rs` (tracked Rust binary entrypoint in `packages/aethyme/rust`)

## Likely Entrypoints

- `packages/aethyme/rust/crates/aethyme-cli/src/main.rs` (tracked Rust binary entrypoint in `packages/aethyme/rust`)
- `packages/aethyme/rust/crates/aethyme-engine/src/bin/aethyme-engine-cli.rs` (tracked Rust binary entrypoint in `packages/aethyme/rust`)
- `packages/aethyme/rust/crates/aethyme-graph-indexer/src/bin/aethyme-graph-index.rs` (tracked Rust binary entrypoint in `packages/aethyme/rust`)

## Caution Zones

- `target` (likely generated, vendored, fixture, or migration-heavy area)
