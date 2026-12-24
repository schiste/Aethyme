# Area notes: garbage collection

Last Updated: 2026-12-24

## Plans, journals and unattended deletion

`gc apply` runs only the plan whose digest you pass, and a confirmed journal is
resumed by later writable broker opens, so a change to apply logic also runs
during ordinary commands.

Area: `gc.rs`, `gc/`, `gc_sweep_service.rs`.

- The plan digest binds the command-metrics cutoff, not the log's bytes. Apply
  re-reads the log and drops only rows older than the cutoff.
- Writers of `command-metrics.jsonl` take the metrics lock, but give up after
  2 s and append anyway. `gc apply` holds it from read to rename; the
  unattended trim locks only to copy the tail.
- A resume that keeps failing is backed off by journal hash. An explicit
  `gc apply` ignores the backoff.
- Only the detached worker is paced: rate limit, one deleter per host, throttle
  at memory warning, stop at critical. `finish`, `finish cleanup <id>`,
  `gc apply` and `gc sweep` run at full speed.
- Delete cache trees relative to pinned directory descriptors
  (`gc/tree_removal.rs`), never by recursive path removal.
- The launchd sweep service only invokes the public `gc sweep`; policy and
  retry state stay in the broker.

Proof: `tests/gc.rs`, `gc/journal_drift_tests.rs`, `tests/gc_sweep_cli.rs`.
Detail: `docs/reference/cli.md` (gc),
`docs/guides/automatic-checkout-maintenance.md`, "Background deletion pace".
