# Cross-worktree writer contention diagnostic

Run a fixed pair of real broker writer processes against a private, disposable Git fixture. Each worker has its own broker-created linked worktree and session. The workers claim the same exact path in the shared repository broker SQLite database under verify-only delivery policy, where leases record advisory intent. Both workers rendezvous before launching and again after spawning their CLI children. The diagnostic requires both children to be alive and measures the overlapping command windows.

```sh
python scripts/measure_writer_contention.py \
  --binary /absolute/path/to/trial/aethyme \
  --scratch /absolute/path/to/private/scratch \
  --rounds 3 > writer-contention.json
```

Use a trusted executable and existing private scratch outside live checkouts. The fixture inherits no ambient process configuration, places its home, host state, caches, Git repository and worktrees under its temporary root, restricts Git transport to local files and disables the update check. Its GitHub CLI stub refuses commands. The bare local origin is created by clone. Delivery is disabled. The fixture is removed on exit. The two-worker cap is fixed and rounds are bounded from one through ten. Each command has a deadline.

For every pair the diagnostic verifies both successful receipts, exact durable lease holders and the advisory overlap. Releasing one holder must preserve the other. Releasing the second must clear the overlap. It then verifies independent writes to the same tracked filename in each worktree, restores those files, checks common Git metadata and distinct branches, confirms the seed and local origin refs stayed fixed, and checks SQLite with `PRAGMA quick_check`. Any failed check fails the diagnostic. The report records command wall latency, observed overlap duration, advisory warning counts, and accepted-claim counts alongside the trial executable digest.

The observed window measures overlapping broker CLI lifetimes. It cannot determine concurrent SQLite transaction execution or lock wait separately from other broker command work. This small, local fixture exercises lease writes, release and worktree isolation. It provides no production-user population, throughput estimate, saturation curve, proof of concurrent knowledge publication, or approval of product policy.

The checked-in JSON result records one observed run. Re-execute with a pinned binary for comparable host-specific evidence. Run the optional real CLI test with `AETHYME_WRITER_TRIAL_BINARY` set; ordinary tests also exercise environment isolation, bounds and a missing durable lease failure.
