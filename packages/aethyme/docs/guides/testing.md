# Testing Guide

Last Updated: 2026-12-26

The product tests run in Rust. The separate `packages/aethyme-eval`
package runs its own Python tests with hash-locked dependencies.

## Running It

The default runs tests affected by changed crates with bounded local
resources:

```bash
packages/aethyme/scripts/test-like-ci.sh
```

It uses one Cargo build job, two nextest test workers, no retries, and stops
after a failure. Passing test output stays quiet; failed test output appears
in the final report, and compiler errors remain visible. These are defaults:
set `CARGO_BUILD_JOBS` or pass nextest options after `--` to explicitly raise
the resource limits.

A repository-wide input such as `Cargo.lock`, a workflow, or nextest config
requires workspace coverage. The default command runs that coverage with the
same bounded local profile. It does not silently switch to CI concurrency.

For a fast single-crate unit pass, select a package and its library target:

```bash
packages/aethyme/scripts/test-like-ci.sh --package aethyme-broker --lib
```

This skips the script's workspace-binary prebuild. A test helper may still
build a binary it needs on demand, using the same Cargo job limit.

Use `--full` to explicitly request the CI nextest profile and full workspace
coverage:

```bash
packages/aethyme/scripts/test-like-ci.sh --full
```

That profile keeps CI's retry and failure-reporting behavior. CI also runs
examples and doctests in separate steps. If a focused local run fails, choose
a named test or broaden coverage deliberately; the script does not retry or
launch a verbose second run automatically.

The `ci_validation` contract keeps CI workflows on this script. `-j 1` is a
nextest test-worker setting; Cargo compile parallelism is separately controlled
with `--build-jobs` and `CARGO_BUILD_JOBS`.

No venv, no `pip install`, no `pyproject.toml`.


## Where The Time Goes

Measured on 2026-10-07 on a 10-core workstation at load average 67, with
other agents building:

| Run | Wall time |
|---|---|
| `test-like-ci.sh --full`: 3,722 tests, nextest, parallel | 5m21s (test phase) |
| The same suite serially, `cargo test --test-threads=1` across every target | about 2 hours |
| CI, the "Rust workspace tests" job | about 8 minutes |

What makes a serial run slow is not sleeping. The slowest tests are
process-heavy and do real work: enrollment and upgrade flows that run many
`aethyme` and `git` subprocesses. The top five took 53 s, 26 s, 26 s, 22 s
and 15 s. Parallel scheduling across all test binaries overlaps them; a
serial run adds every one up.

Real-time waits are small and deliberate. The five longest tests that wait
on a clock:

| Test | Time |
|---|---|
| `gates_cli::independent_repositories_share_gate_host_resources_and_release_them` (lease renewal) | 7.5 s |
| `merge_e2e::a_first_broker_timeout_defers_the_submission_and_a_repeat_rejects_it` | 6.6 s |
| `operations_e2e::bounded_remote_write_timeout_is_journaled_unknown_and_blocks_retry` | 5.9 s |
| `operations_e2e::a_read_does_not_wait_behind_a_held_lock_or_a_blocked_repository` | 5.2 s |
| `gates_e2e::slow_gate_emits_heartbeat_progress` | 3.2 s |

Together they come to about 28 s, overlapped in a parallel run. Their
budgets were raised on purpose: `bounded_remote_write_timeout_…` uses 5 s
rather than 1 s because preparing the operation alone could exceed 1 s
under load. Shortening them would buy little and bring flakiness back, so
they stay.

### Keeping tests hermetic

Two flaky tests sent an agent into a two-hour serial run on 2026-10-07. Both
read state the test did not own:

- **`closed_worktree_gc`** inherited the operator's `AETHYME_WORKTREE_ROOT`.
  Every test repository's worktree root then landed in one shared container,
  and GC counted the other tests' roots as orphans, so the plan digest moved
  between `plan` and `apply`. The fixture now pins its own worktree root with
  `Broker::with_worktree_root`.
- **`gates_e2e`'s label test** read the gate pidfile from inside the gate
  command. The broker writes that file just after it spawns the command, so
  the read raced the write.

A test that needs a host-level location should own it: pass a temporary
`AETHYME_HOST_STATE_DIR` (canonicalized on macOS) or a `with_worktree_root`,
and never read the operator's environment.

## Test Tiers

### Unit tests, per crate

In-module `#[cfg(test)]` tests over the crate's own types. They own the
detail: detectors and fixers in `aethyme-quality`, hygiene rules in
`aethyme-enhance`, graph views in `aethyme-engine`, lifecycle in
`aethyme-broker`.

### Implementation-blind CLI suites — `aethyme-cli/tests/`

These drive the built `aethyme` binary as a subprocess and assert on
stdout, exit codes, and the files it writes. They import no product
crate. That is why the pytest versions survived every phase of the
python-retirement while the code underneath them was replaced — they test
the contract, not the implementation — and it is why they were ported
rather than rewritten.

| Suite | Subject |
|---|---|
| `enhance_cli.rs` | `enhance deploy/verify`, generated onboarding and act artifacts, experience telemetry, the deployed SessionStart hook end to end |
| `ai_ready_cli.rs` | `ai-ready` report shape, formats, exit codes |
| `autofix_cli.rs` | `autofix` dry-run/apply, risk buckets, the approval gate, protected paths |
| `explore_summary_cli.rs` | the `explore-summary` projection, byte for byte |
| `local_workflow.rs` | `repo inspect`, `task pack/anchors/scope/next/expand`, `graph node/children/overview`, `query deps/impact` over a freshly indexed repo |
| `skills_cli.rs` | `repo deploy-skills` / `compile-skills` and the ranked command/entrypoint collection |
| `skill_templates.rs` | the skill card, references, and the progressive-disclosure ladder |
| `playground_hygiene.rs` | deployed root guidance and the two playground shell scripts that grep it |
| `commit_hygiene_cli.rs` | `repo commit-message-template` / `lint-commit-message` |
| `intents_cli.rs` | the explore intent catalogue |

### Repo-hygiene suites — `aethyme-testkit/tests/`

Checks that belong to the repository rather than to any product crate:
`docs_hygiene.rs` (links, required docs, last-updated stamps, JSON
fences), `pr_template.rs` (the four contract labels and the cardinal-rule
self-check), `grammar_provenance.rs` (tree-sitter manifest shape,
licenses, and `grammar.wasm` checksums).

`grammar_provenance.rs` also carries the release gate, which is
`#[ignore]`d because it is expected to fail until every grammar records a
pinned upstream ref:

```bash
cargo test -p aethyme-testkit --test grammar_provenance -- --ignored
```

### Integration-test binaries — one per crate

Cargo builds every file under a crate's `tests/` as a binary of its own,
and each of those binaries links the crate and all of its dependencies
again. With about 250 suite files, linking was most of the workspace's
test compile time. Most crates therefore set `autotests = false` and
gather their suites as modules of one binary, `it`, whose root is
`tests/it.rs`. A suite keeps its file and its test names, which gain the
suite as a prefix:

```bash
cargo test -p aethyme-broker --test it merge_e2e::
cargo nextest run -p aethyme-broker -E 'binary(it) & test(/^merge_e2e::/)'
```

A suite stays a binary of its own, listed as a `[[test]]` target in its
crate's `Cargo.toml` with the reason, when it:

- re-runs its own binary with `--exact <test name>` to get a child process
  (inside `it` the name would gain a module prefix);
- changes process-wide environment variables, which would race the other
  suites when `cargo test` runs `it` in one process; or
- is selected by name (`--test <suite>`) by a gate in `.aethyme/gates.toml`
  or by a release workflow, which then builds only that suite.

A new suite needs a `#[path = "<suite>.rs"] mod <suite>;` line in
`tests/it.rs`, or its own `[[test]]` target. `aethyme-testkit`'s
`test_targets.rs` fails until it has one, because with `autotests = false`
Cargo would otherwise never build it.

### Product path (no Python at all)

The exit criterion of the retirement is that a `cargo install` user never
needs an interpreter. `.github/workflows/oss-ci.yml` proves it in the
`product-path-no-python` job: it installs the binaries, builds a PATH
containing nothing else, asserts no `python`/`python3` is reachable, and
then runs the full product surface — enhance deploy/verify, ai-ready,
autofix, the deployed SessionStart hook, indexing, and the explore chain.

## Where CI Runs

Merging to `main` does not start a test suite. Full release workflows run
when a release is cut, on two schedules, and on request. Pushing a `v*` tag
starts `release.yml`, which runs, in parallel, the fast gates (rustfmt,
clippy, the `FAST_GUARD_SUITES` guards and `ci_validation`; a failure cancels
the run), the workspace suite (it reuses an OSS CI run on the same commit that
is running or passed, otherwise it dispatches one, and waits for it) and every
platform build; the attach job needs all of them. After the suite and the
Darwin build it also runs the macOS tests, unless they already passed on the
same commit before the tag, and publishes only once they pass.

On a schedule, `macos-suite.yml` runs the workspace suite on macOS every night,
`macos-nightly.yml` measures coverage on Linux every night and, on Sundays, runs
the suite, examples and doctests on Apple Silicon, and
`product-performance.yml` compares latency without gating anything. Aethyme
Gates, OSS CI (lint, the product path, the broker performance controls and the
whole suite), Windows smoke and the release-targets build otherwise run on
request only. A push to `main` starts only the Homebrew rehearsal, a single
read-only Ubuntu job that runs when the publication path changes and never
writes to the tap, and the cache warm-up job described below, which runs when
`Cargo.lock` or `rust-toolchain.toml` changes.

`.github/workflows/release-cache-warm.yml` runs on `main` (dispatched by the
last job of a successful release, or by hand; no schedule) and saves the
Rust build caches that a release run restores (per-target release builds, the
fast-gate builds and the workspace-suite build). It compiles and runs no tests.
A cache saved on a tag or branch is visible to that ref alone, which is why
only a `main` run can warm a release. A push to `main` that changes the
lockfile or the toolchain saves the test build's incremental state at once, so
branch runs on that `main` restore it. A release branch and its tag cannot:
their version is not on `main` yet.

OSS CI splits the suite into ten shards balanced by measured duration.
`.github/nextest-shard-plan.txt` lists the heaviest test modules of shards 1 to
9; shard 10 runs everything else, so a new or renamed test runs exactly once
without a plan change. Rewrite the plan when the run telemetry shows one shard
well above the others, from the shard reports of one or two runs:

```bash
gh run download <run> -p 'rust-tests-junit-shard-*' -D <dir>
python3 .github/scripts/nextest-shard-plan.py plan <dir> [<dir>...]
bash .github/scripts/test-nextest-shard-plan.sh
```

Aethyme Gates and the macOS workflow still split by hash.

Pull requests to `main` or `master` run the cross-process contract check
and a secret scan. Once a PR is ready for review, `pr-regression.yml`
compares its merge tree with the base commit. New commits and base changes
replace earlier runs. Editing a title or description leaves the tests alone.

- Changes to `packages/aethyme-eval` run pytest on Linux. Runner and process
  changes also run the runner and process tests on macOS. The optional writer
  contention test needs a separately supplied `AETHYME_WRITER_TRIAL_BINARY`.
- Rust changes use `test-like-ci.sh --changed` and include reverse dependencies.
  CI builds a single nextest archive and runs the selection in six hash
  partitions. An individual partition can be empty. The build rejects a
  selection with no runnable tests. Workspace inputs and changes to
  `pr-regression.yml` exercise the full workspace. Changes confined to other
  workflows, actions or regression routing run the `ci_validation` contract.
- Changes to the Windows CLI entry point or its smoke script run the supported
  Windows CLI smoke tests on a native runner.
- Docs alone require no product build. A mixed change runs each applicable job.
  The workflow uses a read-only token and never persists checkout credentials.

To run the suite on a branch before merging, or on a commit with no tag:

```bash
gh workflow run oss-ci.yml --ref <branch>
gh workflow run windows-release.yml --ref <branch>
gh workflow run release-targets.yml --ref <branch>
gh workflow run aethyme-gates.yml --ref <branch>
```

A broken change that only the heavy suites catch is therefore found when the
release tag runs them, so dispatch OSS CI on the release branch before merging
it (see `releasing.md`). The release reuses that run when it is on the tagged
commit.

## What The Suite Proves

- repository indexing and graph navigation
- Explore, its readers (`explore-summary`, `verify-targets`), and the
  trust/observability contract
- `enhance deploy`/`verify` deployed artifact bytes
- scorecard (`ai-ready`) and `autofix` behavior, via the router
- broker lifecycle: sessions, leases, gates, merge queue, hooks

## Test Support

Everything shared lives in the `aethyme-testkit` crate
([`../../rust/crates/aethyme-testkit`](../../rust/crates/aethyme-testkit)),
a `publish = false` workspace member consumed only as a dev-dependency,
so it can never enter `cargo install`:

- `bins` — builds and resolves `aethyme`, `aethyme-engine-cli`, and
  `aethyme-graph-index`. A failed build **asserts**; it never skips.
  Environment-dependent skips are a known gate blind spot — a suite that
  quietly skips its subject looks exactly like one that passes. (The
  pytest harness had an `AETHYME_REQUIRE_LOCAL_ENGINE` opt-in for this;
  strict is now the only mode, so the flag and its second CI lane are
  gone.)
- `invoke` — runs the router with merged stdout+stderr, optional cwd and
  stdin.
- `repos` — programmatic fixture repositories, built on demand and never
  checked in (CONTRIBUTING's fixture rule).
- `paths` — the three checkout roots, resolved from `CARGO_MANIFEST_DIR`
  rather than cwd.

### The live broker database is not the suite's to touch

A test binary's working directory is its crate directory, which sits inside
a real checkout. Broker state is per-repository and resolves through
`main_root()` — the git *common* directory's parent — so from a worktree it
lands in the main checkout. A CLI spawned by a test therefore has a path to
the developer's own `.aethyme/broker.db` that nothing in the test wrote.

Two rules keep that path harmless (#163):

- **A metric never migrates.** The post-command metric hook opens the
  database only if one already exists at exactly this binary's schema
  version, and otherwise writes nothing. Before this, `cargo test
  --workspace` on a branch that added a migration moved the shared database
  ahead of every installed `aethyme` on the machine — silently, and long
  before the branch merged. Recovery was manual.
- **`AETHYME_BROKER_DB` pins the file.** Set it to an absolute path and
  every opener uses that database instead of `<repo>/.aethyme/broker.db`.
  It is used verbatim, so a relative value resolves against the process
  working directory. Unset in production; a harness that wants a database
  it owns, rather than one it merely does not corrupt, sets it.

## Static Analysis

```bash
cd packages/aethyme/rust
cargo clippy --workspace --all-targets
```

`ruff` left with the Python it linted (2026-08-06). `pyright` and
`vulture` were dropped on 2026-08-01: both were configured to analyze
`src/`. Vulture earned its place in 2026-05 by catching a 2,500-line
unreachable subgraph that ruff cleared; the equivalent question on the
Rust side is answered by `cargo clippy` and by dead-code warnings
surfacing at build time.

## The Other Package

`packages/aethyme-eval` is Python and stays that way by operator
decision: an arm's-length acceptance check should not share the measured
system's toolchain. It owns its own tests, its own venv, and its own
gate. Nothing here applies to it.

## Documentation Rule

If a command, contract, or flow changes, update the docs in this directory and keep the docs tests green.
