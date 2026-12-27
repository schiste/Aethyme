# Repo Act lessons: Writing fixtures

- For graph producer test fixtures, use private repositories or clones with
  independent Git metadata. Canonical graph writes intentionally refuse linked
  worktrees and broker-managed repositories; do not bypass that guard.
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
- For JJ workspace-registration performance fixtures, initialize a colocated JJ
  repository and seed checked-out linked Git worktrees. Match their count and
  checkout state across binary arms, then warm one start in each fixture.
  Measure solo starts and simultaneous start batches separately: a shorter
  registration phase can coexist with a slower solo start and a faster batch.
  Verify each start base and exit, binary revision, registrar-path telemetry
  with no fallback, retries, and fixture cleanup. A serial-only run or a
  `--no-checkout` worktree count does not establish the concurrent workload.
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
- For recovery fixtures, exercise the production entry point that persists the
  recovery intent, assert that the intent exists, and only then simulate the
  interruption. An option that skips cleanup or a hand-seeded event does not
  test the producer-to-consumer path.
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
