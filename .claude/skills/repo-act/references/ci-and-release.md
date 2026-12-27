# Repo Act lessons: CI, workflows and releases

- When adding non-Rust controls to a fast lane, verify that mixed and full
  changes also execute them. Test positive fast-lane and negative/full-lane
  classification cases; a green Rust suite does not establish that the
  non-Rust controls ran. Keep the lane conditions exclusive so the full path
  does not repeat the fast validator and its extra tooling. When changing CI
  workflow steps, inspect the Rust CI-contract tests alongside the shell
  classifier tests and keep both aligned.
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
- For repeated CI build-script runs, inspect the checkout action's local Git
  config before attributing recompilation to profiles or cache keys. Persisted
  credentials can add `includeIf.*.path` entries that a fail-closed source
  identity probe treats as uncertain. If no authenticated Git operation follows
  checkout, set `persist-credentials: false` and ratchet both every checkout
  declaration and the resulting local config.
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
