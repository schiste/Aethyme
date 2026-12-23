# Repo Act lessons: Rust builds, formatting and workspace changes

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
- Declare new registry requirements in `[workspace.dependencies]` and inherit
  them from crates with `workspace = true`; run the workspace dependency contract.
- When local compilation is deferred, verify API visibility from the test
  crate, receiver mutability, helper return types and asserted field definitions
  before adding regressions. Integration tests cannot call crate-private APIs.
  Preserve optional-value types in assertions; a compile failure supplies no
  runtime test evidence and needlessly repeats the remote validation cycle.
- For Rust compile review, trace the actual `mod` declarations, including
  `#[path]`, and item visibility from each use site; filenames alone do not
  establish module namespaces or sibling access.
- Before standalone `rustfmt` or `rustc` validation, resolve the owning
  crate's Cargo edition, including workspace inheritance, and pass that edition.
  Formatting rules vary by edition even when the source compiles in both; a
  successful check with a guessed edition can fail workspace CI.
  When adding a Rust module, include its parent declaration file in formatting
  validation: formatting only the new file misses reordered `mod` declarations.
  For scoped checks, use `--config skip_children=true` on the parent; retain
  the repository's required formatting check before publishing.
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
- Bound compilation and test execution separately. With `cargo nextest run`,
  use `--build-jobs 1` for Cargo and `--test-threads 1` or `2` for nextest;
  nextest's `-j` aliases test parallelism, so never use it as the Cargo worker
  cap or combine `-j1` with `--test-threads`. Select nextest’s `local` profile.
  For the Cargo test harness use `-- --test-threads=2`. Verify the profile and
  actual argv used by the gate; a configured local profile has no effect when it
  is not selected.
- When adding a Rust workspace crate, declare its license in the crate manifest
  and check it against the repository’s cargo-deny policy before CI.
- After merging a workspace release into a branch that adds a workspace crate,
  run `cargo metadata --locked` against the merged manifest. A clean textual
  lockfile merge can retain the new crate’s old workspace version; reconcile
  that entry and verify locked resolution before pushing.
