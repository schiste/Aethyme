# Repo Act lessons: Running tests and proving what ran

- For `release_contract` after building the release router and engine, run
  from the Rust workspace with `AETHYME_RELEASE_BINARY_DIR="$PWD/target/debug"`
  so the version check reuses those binaries instead of rebuilding them.
  Verify both binaries match the candidate version and, when release commit
  metadata is required, the exact source commit; do not reuse stale artifacts.
- Cargo integration tests can replace a previously built CLI artifact. Record
  binary hashes before and after tests; matching source revisions alone do not
  prove that the bytes stayed unchanged. Qualify the exact artifacts selected
  for deployment separately from test-built outputs.
- For concurrency-ordering regressions, exercise the real entrypoint and
  synchronize on an explicit test hook at the protected boundary. Assert the
  competing operation's state there; do not infer lock order from sleeps or
  timeouts, or simulate only one side of the race.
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
- Smoke-test each binary against its own CLI contract. Run read-only probes
  outside a Git checkout with isolated home/state; preserve an unsupported
  command as a failed probe instead of treating it as a successful smoke check.
- Give background-writer tests an independent, fixture-owned stop condition
  and a finite write limit. Deliberately breaking production cleanup must not
  leave the test itself writing indefinitely after an assertion fails.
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
- When testing configurable duration or deadline selection, put selection behind
  a pure seam and assert defaults, provider classes and explicit overrides
  without sleeping. Test real timeout cleanup separately with a short test-only
  budget; never reduce a production budget just to speed up a test.
- Before a long or frozen Rust inventory, verify each selected
  `--package`/`--test` pair against the owning package's effective Cargo
  targets: the `tests/` defaults and any `[[test]]` or `autotests` settings
  in `Cargo.toml`, and bind the exact lib/bin/test binary identity. A missing
  target is a setup failure; stop before Cargo instead of treating it as a
  product failure or zero-test result.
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
