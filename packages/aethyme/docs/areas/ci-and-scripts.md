# Area notes: gates, scripts and local builds

Last Updated: 2026-12-24

## Changing gates or build scripts

A Rust gate, the pre-push selection and the capacity wrapper are coupled: tests
fail if a guard stops preceding `cargo-test`, or if a gate's host-capacity
units and limit drift from `with-host-capacity.sh`.

Area: `.aethyme/gates.toml`, `packages/aethyme/scripts/`.

- Run local cargo builds and tests through `with-host-capacity.sh`, so agents
  on one machine queue instead of stacking builds.
- `test-like-ci.sh` without `--full` tests the changed crates with one build job
  and two test workers.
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
