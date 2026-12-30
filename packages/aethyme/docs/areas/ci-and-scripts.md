# Area notes: gates, scripts and local builds

Last Updated: 2026-12-30

## Changing gates or build scripts

Rust gates are coupled to `with-host-capacity.sh`: tests compare each gate's
pool and limit with the script and its units with its cost, and fail if a guard
stops preceding `cargo-test`.

Area: `.aethyme/gates.toml`, `packages/aethyme/scripts/`.

- Run local cargo builds and tests through `with-host-capacity.sh`, so agents
  on one machine queue instead of stacking builds.
- Without `--full`, `test-like-ci.sh` tests changed crates and their reverse
  dependencies with one build job and two test workers. Shared Rust inputs or
  workflow changes run the whole workspace.
- A trigger added to `cargo-test` must also be added to `fast-guards`.
- Every trigger glob must match a tracked file.
- Gate commands that use a database must suffix it with
  `$AETHYME_TEST_DB_SUFFIX`.
- Broker production code has a ratchet on discarded results (`let _ =`).
  Propagate or report a failed state write; lower the number, never raise it.

Proof: `aethyme-broker/tests/gate_policy.rs`,
`aethyme-testkit/tests/ci_validation.rs` and `broker_discarded_results.rs`.
Detail: `docs/guides/testing.md`.

## When GitHub runs the tests

A merge to `main` starts no test suite, so it does not show that the suite
passed. A pull request into `main` that is ready for review runs only the tests
routed from its changed paths; a draft or a stacked pull request runs none.

Area: `.github/workflows/`.

- `pr-regression.yml` selects those tests from the pull request's changed
  files. Shared Rust inputs select the whole workspace; some paths, such as
  most documentation, select nothing.
- `oss-ci.yml`, the whole suite on Linux, starts by hand or when a release is
  cut. Dispatch it on your branch when you need that proof before merging.
- `aethyme-gates.yml` starts only by hand.
- `macos-suite.yml` runs the workspace suite on macOS every night, without
  doctests or examples. If its newest result on `main` failed, or there is none,
  the next release is blocked.
- None of these depends on `broker submit`, which runs the local gates.

Proof: the `on:` block of each workflow and
`.github/scripts/check-macos-suite.sh`.
Detail: `docs/guides/testing.md`, "Where CI Runs".
