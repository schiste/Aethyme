# Aethyme audit ledger

Baseline [8da8c63](https://github.com/schiste/Aethyme/commit/8da8c63225b209afb723f400ac9d946480966b33) on main, merge #2719. A check mark requires discovery, a demonstrated gate, remediation, verification and diff review. Keep each PR to one topic and 3–5 files. Preserve external contracts.

## Wave 1 — Subtract first

- [x] #4 Dead code, zombie exports and orphan artifacts
- [x] #13 Bundle, dependency and supply-chain bloat

## Wave 2 — Trust and architecture

- [x] #11 Configuration hygiene and secret isolation
- [x] #5 Type safety and boundary validation
- [x] #12 Redundant defensive checks
- [x] #14 Architectural layer boundaries — design first

## Wave 3 — Domain correctness and concurrency

- [x] #1 State machines and lifecycle flags — design first
- [x] #7 Error propagation and silent failures
- [x] #8 Races and concurrency — design first
- [x] #9 Duplicate business logic and semantic drift — design first

## Wave 4 — Latency, CPU and memory

- [x] #2 Resource cleanup — one module at a time
- [x] #3 Data fetching and sequential I/O — one module at a time
- [x] #6 Over-fetching and payload size
- [x] #10 CPU hotspots and render churn — one module at a time
- [x] #15 Cache invalidation, stampedes and bounds — one module at a time

## #4 Phase A — Discovery

### Scope and method

- `packages/aethyme/rust/Cargo.toml:1–19` lists 14 members. Trace binary, library, test and build roots, platform includes, module declarations, re-exports, call sites and lint allowances. Rust 1.96.0, rustfmt, Clippy, Cargo tests and optional nextest apply. See `rust-toolchain.toml:4–6`, `.aethyme/gates.toml:47,248` and `.github/workflows/oss-ci.yml:821`.
- `packages/aethyme-eval/pyproject.toml:19–43` defines three console scripts, pytest and Ruff. Trace Python entry points, imports and name reads. No production browser entry, SSR router or CSS bundle surfaced. Node manifests belong to benchmark inputs. Keep frozen fixtures and browser evaluation scripts intact.
- Review conventional module parents and explicit file references across 7,365 Rust source files under crate src trees. Resolve indirect includes and inline modules by hand. No confirmed orphan module, stale rollout switch, commented-out implementation or unbound product route. These are static findings, with no runtime coverage claim.

### Manifest

Rust paths below are relative to `packages/aethyme/rust/crates/`.

| Location | Evidence and defect | Confidence and risk | Proposed change |
| --- | --- | --- | --- |
| `aethyme-cli/src/repository_upgrade/apply.rs:5–12` | Uncalled `apply` suppresses dead code and always passes no resolution file. `command.rs:95` calls the implementation directly. | High, low removal risk. A second entry can drift. | Delete the wrapper and allowance. Retain initial enrollment and the resolution-aware operation. |
| `aethyme-cli/src/repository_upgrade/plan_entry.rs:5–18` | Uncalled `plan` suppresses dead code. `command.rs:79` calls `build_plan` directly. | High, low removal risk. The wrapper hardcodes planning options. | Delete only this wrapper and allowance. Preserve enrollment planning. |
| `packages/aethyme-eval/src/aethyme_eval/runner/finish.py:11,14` | `PRIORITY` has no reads. Reversing model order would rank rate limits ahead of launch failures, unlike `worst` at lines 27–39. | High, low removal risk. Reusing the tuple would change retry decisions. | Drop the tuple and local OUTCOMES import. Test mixed outcomes against the existing order. |
| `aethyme-graph-indexer/src/linker.rs:203–214` | Two stale allowances and comments describe live fields. `linker/reexports.rs:38` filters on both file and kind. | High, deleting fields would break matching. | Keep both fields. Remove obsolete allowances and correct comments. |

### Exclusions and evidence

- The CLI is binary-only (`aethyme-cli/Cargo.toml:10–12`). `src/main.rs:6,9` includes the platform roots. `src/main_unix.rs:37,330` mounts the private upgrade module. Keep the enrollment callers in `src/repository_enrollment/execution.rs:219,228` and `planning.rs:50`.
- Keep the seven modules declared by `aethyme-broker/src/quick_test.rs:3–9`. See `src/lib.rs:613–616` and `src/cli/gates/check_commands.rs:105`. Preserve platform and profiling features, test-only adapters, macros, vendored code and published interfaces.
- Keep operator-facing workload helpers pending caller evidence. See `packages/aethyme-eval/docs/qualification.md:25`. Preserve tracked qualification artifacts under `target/local-resume` referenced by `packages/aethyme/docs/architecture/local-v3-qualification/final-source-2026-10-16/integrity-verifier-v11.py.txt:303`.

### Verification and next gate

The staged Rust reachability check passed in 2.46 s on this checkout. Its 26 rule suites passed in 0.10 s with `--self-test`. The full scan exceeded the 2 s target and missed both CLI wrappers.

## #4 Phase B — Demonstrated gates

- `python3 .github/scripts/rust_checks/dead_code.py` scanned the staged CLI and graph indexer sources in 0.14 s and detected all four unconditional allowances. The existing CI driver loads this rule and its synthetic controls automatically. This focused check complements compiler warnings. It does not parse every Rust token or resolve conditional attributes.
- `tests/test_runner_constants.py` in [PR #2723](https://github.com/schiste/Aethyme/pull/2723) flagged only PRIORITY before removal (1.71 s including pytest startup). A clean run took 1.56 s. Checks are conservative about names referenced elsewhere, including imports and literal strings. Unrelated names can mask a dead constant.

## #4 Phases C and D — Evaluation runner

[PR #2723](https://github.com/schiste/Aethyme/pull/2723) removes the unused ordering and import. The live retry decision and report schema are unchanged. The ten initial outcome tests passed. At 4d0fae2 the full suite passed 286 tests with one optional writer-contention trial skipped for lack of its isolated executable. Test playgrounds ran outside the checkout. The new cases cover both mixed failure orders and preservation of completed and failed_task results. Review found no change to exception handling, scheduling or wire values. GitHub contract and secret checks passed. Broker submission requires interactive human trust of the checkout policy.

## #4 Phases C and D — Rust CLI and graph indexer

Removed the uncalled upgrade wrappers, kept the live linker fields and corrected their comments. The diff leaves CLI dispatch, published types, storage, error paths and concurrency unchanged.

- Baseline on Rust 1.96.0 passed 53 CLI unit tests and 79 of 80 selected integration tests on the first run. The process-group test passed on retry with a local Linux child reaper. The linker baseline passed 2 unit and 27 integration tests after moving temporary playgrounds outside the broker checkout to satisfy its write guard.
- After cleanup the same 162 tests passed with isolated playgrounds and the child reaper for CLI tests. Cargo compiled the affected targets. Scoped rustfmt and git diff whitespace checks passed.
- The focused staged gate passed in 0.17 s with zero findings. All 27 reachability self-test suites passed. The combined repository driver passed in 3.65 s and remains above the focused check budget.
- Human approval recorded for the checkout policy. Broker verification passed. PRs [#2723](https://github.com/schiste/Aethyme/pull/2723) and [#2724](https://github.com/schiste/Aethyme/pull/2724) merged at 86981e2 and ee95d8b. The combined tree matched the verified merge tree. The optional collaboration history report was incomplete on the shallow clone.

## #13 Phase A — Production dependencies and release size

Baseline ee95d8b. Reviewed the 14 Cargo manifests, workspace dependency inheritance, locked normal CLI dependency graph, Python metadata and distribution packaging. No production browser entry or JavaScript chunks. No confirmed trivial native replacements, unused workspace dependencies, production test imports or monolithic cloud clients. The evaluation package has no runtime dependencies (packages/aethyme-eval/pyproject.toml:11–15).

| Location | Finding and risk | Proposed action |
| --- | --- | --- |
| `.github/scripts/rust_checks/workspace.py:41–57` | High confidence. The existing production dependency check rejects testkit but allows Criterion, including renamed target-specific entries. A misplaced benchmark dependency can grow production builds. | Keep the dev dependency at `packages/aethyme/rust/crates/aethyme-cli/Cargo.toml:34`. Reject direct production and build edges by package name. |
| `.github/actions/build-release-target/action.yml:156–170` and `.github/scripts/package-release-archive.sh:30–37` | High confidence. Reproducible archives have no growth check. The four published v0.8.291 tarballs span 35,983,138–40,358,491 bytes. | Check compressed bytes with a separate ceiling per measured target. Allow approximately 10% growth rounded up to whole MiB. Keep archive contents and naming unchanged. |
| `packages/aethyme/rust/crates/aethyme-contract-check/src/main.rs:38` | Keep serde_json. The path-included broker contract module reads PR data in contract_check/pr_lookup.rs. | Preserve explicit path resolution in the existing reachability gate. |
| `packages/aethyme/rust/crates/aethyme-engine/Cargo.toml:21,36` | Keep opt-in heap profiling. The default CLI graph excludes dhat, testkit and Criterion. | Keep parser, storage and security dependencies with nontrivial behavior. |
| `.github/workflows/release.yml:493–497,789–801` | High confidence. The Windows ZIP bypasses the tarball packager. Its v0.8.291 baseline is 10,982,744 bytes. | Check the ZIP in the Linux collection job before generating checksums. |

## #13 Phases B–D — Dependency placement and archive budgets

The baseline accepted a synthetic production Criterion import. The updated rule rejected ordinary, build and target-specific aliases and accepted a dev-only edge. The focused scan of all 14 staged manifests plus controls took 0.15 s. It resolves explicit package aliases and checks direct names. It does not resolve third-party transitive dependencies or aliases defined only at the workspace root.

Added compressed archive checks for Apple Silicon (38 MiB), Linux ARM64 GNU (40 MiB), Linux x64 GNU and musl (43 MiB each), and Windows x64 (12 MiB). Each accepted its exact ceiling and rejected one byte over. The published Linux x64 GNU archive passed. The fixture tarball was byte-identical across the change. Unmeasured targets have no cap. Review the budget when adding a target or intentionally growing the distribution.

All 40 CI validation and 41 release contract tests passed, including the production version check. Bash syntax, YAML parsing, reachability suites and whitespace checks passed. No dependencies or lockfiles changed. The checks add no concurrent operations and propagate failure before publication. No release was published.

## #11 Phase A — Configuration and secret isolation

Wave 1 completed with PR #2725 on a607006. The existing Gitleaks workflow checks added lines (.github/workflows/secret-check.yml:15–25). No browser distribution or frontend env substitution requires a client bundle scan. Configuration belongs at each CLI or worker invocation because these processes also run under different hosts. Keep legitimate optional paths, Git presence flags, test injections and dynamic per-command settings.

| Location | Evidence and risk | Proposed action |
| --- | --- | --- |
| `packages/aethyme-eval/src/aethyme_eval/runner/chau7.py:32–35,48–49,74–77` | High. Remote refusals include arbitrary response text. Server-echoed credentials reach saved details through attempt.py:83–87. Ordinary request headers may be forwarded on redirects. | Keep sensitive headers on the original request and report fixed diagnostics for refusals. Preserve the actionable tab limit message. |
| `packages/aethyme-eval/src/aethyme_eval/runner/chau7_config.py:15–30` | High. Empty values skip the documented fallback. Invalid endpoint or header shapes escape the configuration boundary. | Validate HTTP endpoints and expanded headers once before launch and fail with sanitized Chau7Error. |
| `packages/aethyme-eval/src/aethyme_eval/runner/scoring.py:17–33` | High. Hidden checks import candidate code with the full host environment. | Pass a minimal execution environment and isolated home. |
| `packages/aethyme-eval/src/aethyme_eval/runner/spec.py:53,77` and `shared/jsonl.py:24–28` | High. Resumable launch state is written with default file permissions. | Preserve resume data and restrict state file access from creation. |
| `packages/aethyme/rust/crates/aethyme-broker/src/cli/telemetry/recording_rules.rs:11–17` | High. Padded false and malformed opt-ins enable measurement of read-only commands. | Parse explicit affirmative values at invocation time. |
| `packages/aethyme/rust/crates/aethyme-broker/src/environments/store/settings.rs:7–17` | High. Uppercase FALSE and unknown overrides can enable CI timing. | Normalize the explicit override and preserve CI defaults. |

## #11 Phases B–D — Chau7 endpoint

All three existing integration tests passed at baseline. Eleven synthetic checks failed before remediation and passed in 0.66 s afterward, including pytest startup. The full evaluation suite passed 297 tests with the optional writer-contention binary absent. No live credentials or external endpoints were used.

Validated URL structure and expanded HTTP headers before launch, corrected empty defaults, and scoped configured headers to the original request. Remote refusal text no longer enters saved failure details. The fixed tab-limit diagnostic and HTTP status codes remain available. Review found no changes to RPC method names, payload fields, retry behavior or persisted schemas. Operators using redirects for authenticated endpoints must configure the final URL. State permissions, scoring isolation and Rust telemetry remain open.

## #11 Phases B–D — Hidden scoring and resumable state

PR #2726 merged at 2d54a39. The next four isolation tests failed against the original runner and passed after remediation in 1.07 s. All 301 evaluation tests passed except for one additional optional trial skipped without its isolated binary.

Hidden checks now receive an explicit environment with a temporary home and system search path. This limits inherited credentials but does not sandbox code or prevent filesystem access. State saves use unique owner-only temporary files in the destination directory. The old state survives a replacement error, and the error propagates. Only new saves acquire these permissions. Existing files are unchanged until saved. Review confirmed the launch data needed by resume and ordinary report permissions are preserved. No state schema changes.

## #11 Phases B–D — Broker telemetry

PR #2727 merged at 2f76f55. The original CLI treated both padded FALSE and an unknown token as true. The isolated settings test caught the uppercase override, and the source guard caught reads outside telemetry configuration. Both checks passed after remediation (0.30 s to build the focused test harness, under 0.01 s to execute).

Both consumers now read configuration through one module at invocation time. Only 1, true, yes or on opt in after trimming and ASCII case normalization. Omitted lifecycle overrides keep the CI-dependent default. Unknown nonempty CI providers still count as CI. Invalid Unicode cannot opt into output measurement or override a timing decision to enable recording.

Five existing output-measurement integration tests passed before and after the change. Twelve isolated process cases covered the actual environment readers, including invalid Unicode. Rust formatting, reachability and whitespace checks passed. The focused harness separately compiled the two changed settings modules. No telemetry row schema, public call path, scheduling or error propagation changed. The configuration checks cover the identified boundaries, not all possible environment reads in the repository.

## #5 Phase A — Boundary validation

PR #2728 merged at 3a232c4. Traced Rust CLI and Python evaluation ingress, type suppressions and JSON consumers. No deployed TypeScript frontend. The Rust content gate uses duplicate-aware parsing and typed Serde decoding at `packages/aethyme/rust/crates/aethyme-cli/src/content_gate_runner.rs:40–43,91`. Its unchecked JSON examples below line 147 are test fixtures. Keep them out of the production gate. No Python type-ignore directives found in evaluation source.

Paths below are relative to `packages/aethyme-eval/src/aethyme_eval/runner/`.

| Location | Defect and risk | Proposed action |
| --- | --- | --- |
| `chau7.py:40–52,65–76` | High. Unchecked JSON-RPC envelopes accept mismatched IDs or missing results. Non-object replies and malformed content blocks can raise ordinary Python errors outside the transport handler. | Decode and correlate at ingress. Validate tool results and retain plain-text and structured results. Never retry a mutation. |
| `backend_chau7.py:19–24` | High. A collection or boolean can be persisted as a tab identifier and then used for execution. | Narrow to a nonempty string or integer before saving a handle. |
| `fixture.py:37–45` | High. Unchecked plan values can crash setup. Comparing sets loses duplicate seats. | Validate slot shapes, uniqueness and referenced values before starting agents. |
| `scoring.py:60–67` | High. Non-object files, malformed headlines and absent comparison keys escape the existing score-error handling. | Validate required score fields before assigning results. Preserve legitimate false scores and report invalid inputs. |

## #5 Phases B–D — RPC ingress

Fourteen configuration and mock integration tests passed at baseline. Fifteen new negative cases failed on unvalidated responses, while four valid controls passed. After moving decoding into chau7_response.py, the focused suite with configuration tests passed in 0.94 s. The full evaluation package passed 320 tests with the optional writer-contention binary skipped.

Requests retain the original numeric IDs and wire shape. Capture each ID before I/O, reject mismatched or boolean IDs, validate results and content blocks, and keep notification handling separate. Malformed tool responses clear the session without retrying the call. Server refusals stay sanitized. The adapter checks a tab handle before it can reach the persistence callback. Existing successful text, list and structured results retain their shapes.

## #5 Phases B–D — Plan and score ingress

PR #2729 merged at c679cb3. Twelve malformed cases failed on baseline. All 17 boundary cases passed in 0.72 s after validation. The full evaluation package passed 337 tests, with the optional writer-contention binary skipped. Preserved additional plan metadata and nullable flags. In particular `packages/aethyme-eval/benchmarks/broker/score.py:158–160,352` reports a null observation when no landing exists. Null is a valid observation that cannot satisfy pass_true. Missing required keys and wrong flag types are invalid.

Review confirmed that invalid inputs cannot start a second agent in a duplicate slot or populate a partial score. No change to command execution order or task-specific scoring rules. The adapters cover the manifest entries above. Untyped dictionaries remain in other parts of the runner.

## #12 Phase A — Internal launch defaults

Baseline 5e33ef8 (#2730). No first-party web client. Rust scan found no explicit exemptions for Clippy unnecessary unwrap or redundant pattern matching. That check does not establish semantic necessity of every fallback.

- packages/aethyme-eval/src/aethyme_eval/runner/spec.py:22–33,45,79 — single seats omit moves while plan seats already normalize it. The record writer silently treats a missing internal flag as stationary, risking log attribution to the wrong working directory. Require a complete typed seat in both constructors and remove fallback reads in the writer.
- runner/attempt.py:37–39 is the sole production handoff. Preserve optional plan fields at task_inputs.py:19–35 and reads of older persisted records in nativelog.py. No scoring, fixture or wire changes.

## #12 Phases B–D — Internal launch defaults

The AST gate and single-seat case failed on baseline. All five focused tests passed in 0.76 s after introducing LaunchSeat, including both explicit boolean values. The pytest-aethyme-eval suite passed 342 tests with the optional writer-contention binary skipped. No configured Python type checker. Reviewed the handoff and persistence path. No new concurrency, exception handling or record shape changes.

## #14 Phase A — Store boundary and target design

Baseline e3d2709. No cycle in Cargo normal local path dependencies after resolving the engine alias (aethyme-engine/Cargo.toml). No cycle in top-level relative imports across 109 evaluation modules. Dynamic imports and nested Rust modules are outside these scans. No application web routes or shared UI.

- packages/aethyme/rust/crates/aethyme-broker/src/cli/insights/assembly.rs:16–23,140 directly opens a transaction and executes SQL despite store.rs:3–5. Moving the first read could mix time windows during writes. Other hits in cli/leases.rs:127,263 and cli/tests.rs are test setup or assertions.
- Design decision before implementation — CLI owns whether instrumentation is enabled, the clock and guard lifetime. BrokerStore::insight_snapshot(&self) returns a crate-private opaque read guard or BrokerError. Store opens a deferred transaction and pins the snapshot with the same events read before returning. Release on drop at the original point and on every early return. Unmeasured path opens no transaction. No new public types, dependencies or SQL schema.

## #14 Phases B–D — Insights storage

The new staged reachability rule detected both calls on baseline in 0.12 s. Zero after remediation in 0.10 s. It catches explicit SQLite imports and common connection calls in report code, not aliases or arbitrary dependency cycles. All 28 staged self-test suites passed. Combined reachability took 2.41 s.

Cargo compiled and passed 42 focused unit and 31 integration tests, including a two-connection isolation test with a write between acquiring the guard and reading. Review confirmed the original drop point, error conversion, SQL and time cutoff ordering. No report fields or public exports changed.

## #1 Phase A — Trial lifecycle design

Baseline f5eb798 (#2732). Rust already has explicit host operation guards and local target transitions. The Python runner has independent trial status, attempt launch and outcome fields. No web client. Under packages/aethyme-eval/src/aethyme_eval/runner:

| Source and risk | From | Event | To |
| --- | --- | --- | --- |
| attempt.py:17–54 can reset an occupied slot | pending | prepare | prepared |
| attempt.py:58–63 can relaunch an old attempt | prepared, current attempt unlaunched and undecided | launch | running |
| finish.py:47–65 can collect and score twice | prepared with setup failure, or running with all agents decided | retry permitted | pending |
| finish.py:47–65 can complete a live attempt | same as retry | final outcome | done |

No outgoing edge from done. Reject other combinations with InvalidStateTransitionError before side effects. Keep the existing status writes at their original persistence boundaries. Preserve interrupt.py:27–33 and engine.py:68–83 agent outcomes and the one-retry limit. Independent agent flags and stored field names stay intact.

## #1 Phases B–D — Trial transitions

Nine baseline failures. All 12 focused checks passed in 0.63 s, including the three-flag synthetic control and stale launch attempts. The AST check covers literal assignments and dictionaries in attempt and finish. The full evaluation package passed 354 tests with the optional writer-contention binary skipped. Review confirmed the check runs before resets, starts or collection. The state commit, scoring, retry decision and handle persistence stay in place. These process-local checks do not coordinate simultaneous runner processes.

## #7 Phase A — Error propagation

Baseline 6216ac3. No frontend promises or HTTP handlers. In packages/aethyme-eval/src/aethyme_eval:

- runner/slots.py:21–25 treats all read failures as absent ownership. Raise SuiteError with the original I/O cause for errors other than missing files. Keep malformed markers untrusted.
- runner/clean.py:27–33 rereads the marker and indexes a possibly absent run_id. Use the same ownership check, require the matching run and report failures per slot so other cleanup proceeds.
- shared/proc.py:11–14 ignores signal permission failures. A later unbounded communicate may hang. Preserve process-not-found, propagate permission failures and verify cleanup for the direct child. Optional machine fingerprints and explicitly recorded tab failures stay separate.

## #7 Phases B–D — Slot errors

Three original slot checks failed on baseline. All four passed in 0.70 s including the null state ID control. Full suite passed 358 with one optional skip. Marker I/O errors now retain their cause and cleanup reports failures per slot. Review confirmed a single ownership read at reset, valid run ID required for cleanup and no path deletion on invalid evidence. Concurrent owners are a separate issue. The signal permission test also failed on baseline and remains for the next batch.

## #7 Phase A follow-up — Child termination

On 6780ad9 the shared/proc.py:11–14 catch hides denied signals. runner/services.py:27–30 and runner/cli.py:53–54 would abandon later services if the first signal raised. Attempt remaining stops before reporting the failure, retain the first cause and fall back to killing and reaping the directly owned process when its group cannot be signalled. Never signal an arbitrary saved PID.

## #7 Phases B–D — Child termination

Three failures and one expected process-not-found pass at baseline. Four focused checks passed in 0.59 s. Full suite passed 362 tests with one optional skip. The permission case uses injected signal failure. Denial now surfaces even if the direct child can be reaped. Other group members may survive an OS denial. Review confirmed all service keys are captured before removal and the first failure is chained after attempting every stop.

## #8 Phase A — Slot coordination design

Baseline 51c7568. No payment or frontend event handlers. Rust uses SQLite transactions and operation guards. Specific race under packages/aethyme-eval/src/aethyme_eval/runner:

- options.py:49–57 accepts slots across roots. cli.py:43 locks only the first parent before attempt.py:22–24 claims and clears a slot. Another run can use the second root simultaneously. cli.py:72–77 run-clean locks only the run directory and can race between checking a marker and removing files.
- state.py:15–21 uses a truncating open before nonblocking flock. Avoid truncation and following a lock file symlink. Release handles on acquisition errors.
- Design decision before implementation — after locking the run directory, state.lock_slots(run) takes nonblocking exclusive locks on sorted, resolved, distinct parents of configured and existing claimed slots. Skip the already-held run directory. Unwind partial acquisition on failure. Hold through mutation, including standalone cleanup. Ignore absent historical slots to avoid recreating removed paths. Keep current per-directory lock name and conflict exit. This coordinates cooperating local runners, not unrelated filesystem writers or nested overlapping roots.

## #8 Phases B–D — Slot coordination

Five checks failed on baseline. All six focused tests passed in 0.82 s. Exactly one of ten simultaneous threads holding separate file handles acquired the common second root. Verified release after partial failure, cleanup coverage and safe lock opening. Full suite passed 368 tests with one optional skip. Review confirmed saved claims with existing parents participate even if current slot selection changes. The locks do not reserve slots between runs.

## #9 Phase A — Outcome policy design

Baseline 921cf11. In packages/aethyme-eval/src/aethyme_eval/runner:

- model.py:18–20 and rows.py:15,33 independently list the same unmeasured outcomes in different orders. Drift could count an aborted trial as a task failure. limits.py:7–14,26 duplicates the complement plus the intermediate agent outcome done. Drift could silently bypass unknown-token limits.
- Policy decision before implementation — derive ABORTING from RETRYABLE plus blocked_trust. Use it for unmeasured trial rows. Derive the token evidence set from the closed OUTCOMES minus ABORTING plus done. Keep pending None, unknown legacy values, actual token sums, failure precedence and retry eligibility unchanged. Test all outcomes against the prior behavior. The unrelated retrieval host audit has a different vocabulary. No frontend formatting code.

## #9 Phases B–D — Outcome policy

The duplication gate failed before remediation. Eleven behavior controls passed both before and after the change. All 12 focused checks passed in 0.56 s. Final suite passed 380 tests with one optional skip, including the original 14 outcome tests and all new tests in a separate file. Review confirmed no change to retry priority, scoring or serialized names. The AST gate targets these short outcome groups. No repository-wide jscpd threshold is enforced.

## #2 Phase A — Runner module

Baseline a9bc86f. Scope packages/aethyme-eval/src/aethyme_eval/runner only.

- interrupt.py:19–22 and cli.py:42–44 install process-wide SIGTERM and SIGHUP handlers without restoration, affecting callers after return. Scope registration and rollback partial setup.
- backend_headless.py:24–35 registers a spawned process before calling the record callback. A persistence exception can leave a live process after launch fails. Reap only the locally owned child group on failed handoff. Preserve successful handles and avoid signalling resumed PIDs.
- Context-managed log files, HTTP responses and temporary scoring directories already close on exit. Services have a finally path. No browser resources.
- backend_headless.py:54–57 drops the handle before cleanup, losing retry ownership when signalling fails. Retain live children for retry. The small gap before service registration in services.py is separate from the headless backend.

## #2 Phases B–D — Headless and signal lifetimes

Five checks failed at baseline. All six focused checks passed in 0.69 s with a real child and injected failures. Full suite passed 386 tests with one optional skip. Review confirmed signal restoration on partial setup and exit, rollback of unrecorded child launches, and live process ownership until wait succeeds. Do not send a group signal using a reaped leader's potentially reused PID. This cannot guarantee cleanup of descendants already detached from that leader.

## #2 Phase A follow-up — Service handoff

At d35026a, packages/aethyme-eval/src/aethyme_eval/runner/services.py:16–25 exits the service log context before registration. A close error strands the process outside cli.py's finally sweep. Register inside the log scope without changing service order or lifecycle.

## #2 Phases B–D — Service handoff

Both baseline failures passed after moving registration inside the log scope. Six focused tests in 0.80 s. 388 package tests passed with one optional skip. The one-line production change preserves process arguments, log destinations, exception propagation and service stop order.

## #3 Phase A — Broker insights module

Baseline f7115dc. In packages/aethyme/rust/crates/aethyme-broker/src, cli/insights/assembly.rs:46,164–166 reads all milestones (store/queue/insights.rs:66–80) then prepares one SELECT per historical PR (store/queue/pull_request_owners.rs:28–38). High confidence, medium scaling risk. Use one ordered left join on repository and PR number and fold adjacent rows. Preserve unlinked milestones, nullable times, chronology, insertion order on ties and ascending session IDs. No early display limit because attribution needs the full history. Preserve the single-PR public method and measured snapshot. No async web loaders.

## #3 Phases B–D — Batch PR links

The focused gate caught assembly.rs:166 on baseline and passed in 0.06 s after the join. All 29 staged self-test suites passed. Test-only rusqlite tracing verified one executed statement for 0, 1 and 1,000 milestones. Cargo passed 43 focused unit and 31 integration tests. A separate SQLite comparison on 5,000 synthetic PRs matched the old output, including tied timestamps. The query plan used the existing covering link index and a temporary ordering tree. No general latency guarantee.

Review confirmed matching on both keys and preserved NULLs, unlinked milestones and session order. One statement reads a consistent view, errors still propagate and the public single-PR methods remain available.

## #6 Phase A — Report event projections

Baseline 940d1f3. In packages/aethyme/rust/crates/aethyme-broker/src:

- cli/insights/assembly.rs:37–40,88–95 reads historical stage, cache hit and miss payloads and drops out-of-window rows. Misses only need a count. Push inclusive start and exclusive end into the store, count misses without loading their JSON. Preserve id > 0, LIKE prefix semantics and event order.
- cli/insights/assembly.rs:121–131 uses lifecycle history to reconstruct task windows. Keep the prior lower bound. Keep explicitly requested all-history reports and public event APIs. No GraphQL or SSR surfaces.
- Wildcard review includes whole-row inventory and inspection (collaboration_sensitive/database_inventory.rs, local_authority/inspection.rs), migrations, retention exports and test fixtures. Avoid narrowing those indiscriminately. Gate the report store.

## #6 Phases B–D — Event windows

Three baseline gate findings, zero after remediation in 0.05 s. All 30 staged rule suites passed. Combined reachability passed in 1.88 s on this run. Cargo passed 44 focused unit and 31 integration tests. A SQLite authorizer denied reading payload_json, blocking full event reads while counts succeeded. Compared event IDs and order against the original filter at both boundaries. Review retained LIKE semantics, snapshot lifetime, error propagation and the complete lifecycle history for attribution. No schema, CLI or JSON changes.

## #10 Phase A — Runner CPU

Baseline cf095c6. Only packages/aethyme-eval/src/aethyme_eval/runner.

- engine.py:19–44 scans all N trials for each pending trial even when every slot is occupied. Initialize running seats and occupied slots in one pass. Update on preparation and synchronous completion, preserving arm constraints, plan order and capacity.
- report.py:29–51,71–72,82–102 repeatedly scans the complete table for every arm. Index rows, pairs and setup records by arm once and hoist common metric discovery. Preserve suite order, last duplicate wins, seeded pairing order, missing values and all fields.
- Exclude genuine pairwise fingerprint checks, seeded resampling, CLI setup and file execution order. No JSX render paths.

## #10 Phases B–D — Scheduling and report CPU

Three baseline failures, one release-order control passed. All four passed in 1.36 s after indexing. With 128 waiting trials plus one running, the input traversal count fell from 130 to 2. Contrasts on 20 arms fell from 77 table traversals to 5. These are counts, not elapsed speedups. Ten synthetic seeded reports matched the original implementation, including repeated keys and missing outcomes. 392 evaluation tests passed with one optional skip. Review confirmed reservation before subsequent allocation, release after finish and unchanged pairing and save order.

## #15 Phase A — Runner client lifetime

Baseline 791dadc. Scope packages/aethyme-eval/src/aethyme_eval/runner.

- backend_chau7.py:19,27,32 constructs a Client on every setdefault, including hits. Successful closes and refused creates leave session objects and copies of headers reachable for the whole run. Lazily retain one per attempt key and backend, publish only after successful creation, evict on successful close.
- attempt.py:44 identifies trial, attempt and seat. interrupt.py:1–4 and collect.py:30–37 require the owning connection for close retries. Keep it through failed exec or close. Cold reads and closes after resume still need a client. No automatic retry of mutations. This is a synchronous owner registry, so TTL or LRU eviction could strand a live tab. No client SPA or tenant switch.

## #15 Phases B–D — Client invalidation

Five baseline failures. All five focused checks passed in 0.69 s. Ten launch, poll and close cycles retained zero completed clients. Tests also covered independent backends and attempts, resumed observations, refused creates and explicit close retry after execution failure. The full evaluation package passed 398 tests with no skips after enabling the optional two-writer fixture with the pinned v0.8.291 CLI in private scratch. Review confirmed no retry of create or exec, no new credential persistence and eviction only after successful close. Outstanding or repeatedly failing tabs retain an owner until close or backend disposal.

## Coverage and limits

The checklist records the batches verified in each wave. A passing gate covers the patterns it recognizes. The product is Rust with a standalone Python evaluation package. Browser and Node benchmark inputs were excluded. The initial Rust checks targeted affected modules. Python tests exercised the evaluation package, which has no configured static type checker. Individual focused gates ran in under two seconds here. Combined reachability timings varied. There is no global clone threshold. The later Cargo check in #2776 covers transitive production and build dependencies. These checks do not publish a release or deploy anything.

## Business rules and regression checks after the four waves

Review baseline [7b19699](https://github.com/schiste/Aethyme/commit/7b19699902a2c8be1f01e4a2174e96ffdfad5ba2). Locations below use paths relative to `packages/aethyme-eval/src/aethyme_eval` or the owning Rust crate's `src` directory. The numbers refer to the original source unless a PR is named. H, M and L indicate high, medium and low priority.

### Evaluation and recovery

| Finding | Location | Failure and regression check | PR |
| --- | --- | --- | --- |
| H1 | `runner/slots.py:35` | A new run could replace a prepared checkout. Test contention between run and attempt owners, including cleanup and resume. | #2747 |
| H2 | `runner/collect.py:30` | Failed close could still release the workspace. Keep it reserved until exit is confirmed. Exercise repeated failures and cleanup. | #2748 |
| H3 | `runner/backend_headless.py:52` | A reaped leader hid living descendants. Exercise group teardown, retry after denied close and a kqueue registration error. | #2745 |
| H4, M8 | `runner/scoring.py:51` | A stale or invalid result could pass or escape retry. Require successful commands, a fresh score and valid counters. Distinguish invalid measurements from a measured failure. | #2746 |
| H5 | `improve/__init__.py:151` | Moving or relabeling a report defeated replay checks. Compare normalized observations independently of location and row order. | #2744 |
| H7, M6 | `runner/limits.py:29`, `runner/collect.py:15` | Admission at the exact limit and incomplete subagent counts understated cost. Test equality and partial usage before scheduling. | #2750 |
| M4, L1 | `runner/finish.py:64`, `runner/plan.py:10` | Retrying could skip a trust refusal. Retain the block and reject empty plans with actionable guidance. | #2751 |
| M5 | `runner/cli.py:24` | A resume could mix launch settings. Check the original launch options before starting new work. | #2752 |
| M7 | `runner/fingerprint.py:20` | Repeated CLIs overwrote setup information. Test distinct seat identities and preserve single-seat keys. | #2749 |
| Recovery | `runner/attempt.py:22`, `runner/state.py:31` | A killed writer could leave ownership without a checkpoint. Persist intent first, exercise interruption and refuse damaged checkpoints before mutation. | #2766, #2772 |
| Nested owners | `runner/slots.py:35` | Cleanup of an outer checkout could erase an inner run. Test nested paths, simultaneous contenders and process death. | #2773 |
| Independent captures | `improve/__init__.py:151` | Identical independent observations were ambiguous. An optional private host receipt binds each payload to a distinct capture. Test substitutions and missing receipts. Without that independent collector, keep the conservative replay rule. | #2768 |
| Budget arithmetic | `improve/__init__.py:140` | Binary rounding skewed fractional totals. Check exact budget equality, small overages and multiple charges. | #2770 |

### Broker, reports and tools

| Finding | Location | Failure and regression check | PR |
| --- | --- | --- | --- |
| H6 | `broker/finish/close.rs:21` | A repeated finish could undo retention. Test repeated closure with retention and explicit cleanup. | #2760 |
| H8 | `merge/submit_queue.rs:120` | A late submission could revive a superseded head. Serialize same-session submission and test a competing caller. | #2762 |
| M1 | `update/activation.rs:54` | Activation failure could lose the rollback pair. Inject completion failure with and without a previous fallback. | #2764 |
| M2 | `cli/submit/submit_command.rs:23` | File limits described the head before catch-up. Check the actual submission head. | #2761 |
| M3 | `store/queue/merge_submission.rs:18` | A reused entry retained an old verification base. Check a repeated head against a new upstream commit. | #2763 |
| M9 | `gates/preflight.rs:30` | Refused launches counted as executed. Separate refusal counts from measured executions. Older samples without child identity can remain ambiguous. | #2758 |
| M10 | `store/queue/insights.rs:15` | Closed work without a terminal event appeared active. Preserve coverage and omit unclassified rows from classified outcomes. | #2759 |
| L3 | `insights/events.rs:81` | Input order determined the earliest failure. Test out-of-order and pre-session events. | #2765 |
| Delivery policy | `insights/report.rs:76` | Opening a PR could count as delivery. Require landing or merge evidence in both modes. Recomputed historical reports can show fewer landed sessions. | #2767 |
| Report cost | `insights/report.rs:117` | Grouping cloned gate histories. Assert borrowing and compare serialized output. On 100,000 synthetic entries allocation requests fell from 220,407 to 414 with byte-identical JSON. | #2769 |
| M11 | `query_cli/subcommands.rs:38` | Path and file ID lookups disagreed. Test a known dependency, leaf and missing file. | #2756 |
| M12 | `pipeline/build.rs:79` | Removed symbols survived reindexing. Verify pruning and persistence of cleanup work after deletion fails. | #2755 |
| M13 | `explore/observability/readiness.rs:24` | Staleness and readiness contradicted each other. Check both fields on a stale source. | #2757 |
| M14 | `deploy/verify.rs:83` | Invalid hook settings returned success. Exercise malformed settings and the resulting verdict. | #2754 |
| L2 | `engine/inspect.rs:25` | Unknown detector names produced a clean result. Reject unknown names explicitly. | #2753 |
| Schema integrity | `schema/runner.rs:5` | Invalid versions looked uninitialized and a failed commit left a transaction open. Check both markers under the write lock and roll back on failure. Preserve compatible additive schemas. Exercise deferred constraint failure and concurrent migration. | #2775 |

### Follow-up findings from the combined checks

- #2778 addresses `runner/headless_status.py:21` after #2745. The native macOS job caught a context-manager assumption that a permissive mock had hidden. Close the queue explicitly, test exceptions as well as normal returns and keep the leader unreaped. The seven restricted-interface cases failed before the fix. A second native failure at `runner/headless_status.py:54` exposed Darwin returning `EPERM` for an exited leader. Accept that result only with evidence of a prior exit and a probe confirming the process group is gone. Keep other permission errors visible. All 499 evaluation tests passed locally and the native process job passed on macOS.
- #2777 separates the queue decisions at `broker/finish/close.rs:230` after #2760. All 160 comparisons of status, details, delivery and entry presence retained the same warnings, actions and finalization counts. Production code in the original file fell from 453 to 388 lines.
- #2779 covers a V2 false negative in `walk/skip.rs:23`. Under a snapshot directory inside `.cache` or `build`, a tracked README disappeared from link inspection. Filter relative to the scan root and test both excluded ancestors and genuine in-tree exclusions.
- #2782 and #2784 address the same excluded-ancestor problem in content and route checks at `detectors/data_ui_coverage.rs:33` and `detectors/schema_drift/typescript.rs:19`. Use `detector_entries` for both groups. Exercise visible, hidden and build-directory roots with the same fixtures, including excluded paths inside the repository.
- #2780 covers a separate input error at `fix/mod.rs:58`. Composing a relative checkout path with a proposal that already included it could double the prefix. Test the CLI convention of one canonical root for collecting and applying patches. Preserve generated-file protections.
- #2781 covers `broker/leases/close_judgement.rs:1109`. When another SQLite writer held the lock, a cold open-file scan could exhaust the cleanup deadline. Probe for a writer before the first scan, roll back and defer on contention. Preserve the final transactional check and propagate other errors. All 20 focused tests passed, including both existing deadlines without any increase.
- #2783 addresses the single-runner limit in `.github/workflows/pr-regression.yml:114`. The reverse-dependency suite on #2779 took 35 minutes 34 seconds of a 45-minute budget. Build one archive, check that the filter matches runnable tests and run six partitions. Two workflow contract tests failed on the previous schedule, then all 42 passed. The selection check rejected both empty and ignored-only inventories.

### Scope and evidence

- The combined Rust candidate passed 461 focused tests, including the seven failures from an earlier interrupted local run. Run playground fixtures outside a Git worktree and leave their isolated Git configuration intact. The combined code passed all-target Clippy with warnings denied.
- The first combined evaluation tree passed 489 Python tests before the additional #2778 cases. Twelve concurrent SQLite writers preserved all 300 writes, with clean integrity and foreign-key checks. The graph indexer passed 310 tests.
- At the baseline, a whole-function comparison of at least 60 lexical tokens found seven Rust groups with 715 redundant tokens in 2,735,450 eligible tokens. No Python group matched. The comparison excludes partial and approximate clones. #2774 unifies `environments/prebuild/checkout.rs:7` and `environments/shared/inputs.rs:12` and checks NUL-delimited paths, whitespace and failure diagnostics. Versioned storage encoders and policy loaders remain separate because their compatibility requirements differ.
- #2771 adds path-based CI for ready PRs. Workflow contracts, affected Rust tests, Python evaluation, macOS process handling and Windows CLI smoke checks have separate triggers. Changes to the dispatcher itself exercise both native jobs. Release publication stays manual.
- Cargo dependency review walks locked package IDs and normal and build edges across all targets and features. Development edges and the test harness root are excluded. Of 411 resolved packages, 396 were reachable. Neither `criterion` nor `aethyme-testkit` was reachable. Multiple versions are reported for review. Synthetic checks reject a renamed indirect build dependency, unresolved edges and a workspace without production roots.

### PR regression selection under concurrent merges (audit #8)

- In runs 52060007272 and 52060982527, `.github/workflows/pr-regression.yml:37` selected a base outside the shallow checkout. Scope stopped before scheduling tests. At line 110 the Rust job independently read the same stale event value.
- Use the first parent of the tested merge for both decisions. The contract test failed on the old workflow. A depth-two fixture reproduced the missing object and selected only the PR's Rust change after the fix, excluding an unrelated evaluation change on the base.
