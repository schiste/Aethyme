# Area notes: the proof lane

Last Updated: 2026-12-24

## The gate

`proof check` fails only on a natively replayed refutation whose exact bytes
are still at head; inputs it cannot read pass, so a pass is not a proof.

Area: `aethyme-broker/src/proof_lane.rs`, `proof_lane/check.rs`, `locate.rs`.

- `unknown`, `error`, unreplayed refutations, a disabled lane and an
  unresolvable head never block. A later proof of the same bytes supersedes.
- A symbol that moved is still found by content. If several identical windows
  match and none is at the recorded lines, it is counted `stale`, not blocked.
- Only per-diff (`breeze`) ledger rows are read, never `flight` or `cert`.

Proof: `proof_lane/tests/check_tests.rs`, for example
`only_a_replayed_refutation_of_unchanged_bytes_blocks`.
Detail: module comment of `proof_lane/check.rs`.

## Adapters are not trusted

Proof adapters are untrusted: a missing or invalid `result.json` is `error`,
and an undecided run that reports no tokens is charged the per-target cap.

Area: `proof_lane/adapter.rs`, `result.rs`, `execute.rs`.

- An adapter that declines to start (`adapter_unavailable`) and spent nothing
  is not charged. One that spent tokens first is charged as an `error`.
- The broker kills the adapter's process group at the wall deadline, past the
  token cap its `progress.json` reports, or past a 1 MiB log.
- `proof run` runs adapters in a `git archive` export of the head, not in a
  live worktree.
- A budget can only refuse what the ledger records: a row that cannot be
  appended is reported, not dropped silently.

Proof: `proof_lane/tests/adapter_tests.rs`, for example
`a_run_that_ends_without_a_decision_and_reports_no_tokens_is_charged_the_cap`;
`progress_tests.rs`.
Detail: module comment of `proof_lane/adapter.rs`.
