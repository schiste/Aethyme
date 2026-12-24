# Area notes: gates, scripts and local builds

Last Updated: 2026-12-24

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
- `oss-ci.yml` runs only on request, so a merge does not show that the suite
  passed. Dispatch it on your branch when you need that.
- Gate commands that use a database must suffix it with
  `$AETHYME_TEST_DB_SUFFIX`.
- Broker production code has a ratchet on discarded results (`let _ =`).
  Propagate or report a failed state write; lower the number, never raise it.

Proof: `aethyme-broker/tests/gate_policy.rs`,
`aethyme-testkit/tests/ci_validation.rs` and `broker_discarded_results.rs`.
Detail: `docs/guides/testing.md`.
