# Area notes: command telemetry

Last Updated: 2026-12-24

## Spans on worker threads

The span recorder is thread-local, so a worker thread records nothing unless it
installs the recorder taken with `phase_telemetry::active()` on the thread that
hands it the work.

Area: `aethyme-broker/src/phase_telemetry.rs`, `phase_telemetry/`.

- Spans are totals, not a partition: they nest and add across threads, so do not
  sum them against the wall time.
- Name a span for the operation, never for an argument, and document a new one
  in `docs/architecture/cross-process-consumers.md`.

Proof: none named; see `install` and `active` and their use in
`worktree_report.rs`.

Detail: the module comment of `phase_telemetry.rs`.
