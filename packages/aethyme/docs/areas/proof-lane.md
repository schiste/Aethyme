# Area notes: the proof lane

Last Updated: 2026-12-24

## The gate

`proof check` fails only on a refutation the adapter marked as replayed, whose
exact lines are still in the same file at head; inputs it cannot read pass, so a
pass is not a proof.

Area: `aethyme-broker/src/proof_lane.rs`, `proof_lane/check.rs`, `locate.rs`,
`cli/proof_check.rs`.

- The broker does not replay anything itself: `replayed` is the adapter's flag.
- `unknown`, `error`, unreplayed refutations, a disabled lane and an
  unresolvable head do not block. A later decisive row for the same symbol and
  bytes (a proof, or an unreplayed refutation) supersedes a replayed one.
- A symbol that moved within its file is still found by content; a renamed or
  moved file is not followed. If several identical windows
  match and none is at the recorded lines, it is counted `stale`, not blocked.
- Only per-diff (`breeze`) ledger rows are read, never `flight` or `cert`.

Proof: `proof_lane/tests/check_tests.rs`, for example
`only_a_replayed_refutation_of_unchanged_bytes_blocks`.
Detail: module comment of `proof_lane/check.rs`.

## Adapters are not trusted

Proof adapters are untrusted: a bad or missing `result.json` after a normal exit
is `error`; an undecided run that started, did not decline and reported no tokens
is charged the per-target cap.

Area: `proof_lane/adapter.rs`, `result.rs`, `execute.rs`.

- An adapter that declines to start (`adapter_unavailable`) and spent nothing
  is not charged. One that spent tokens first is charged as an `error`.
- A run killed at the wall deadline is `unknown` (`timeout`). Past the token cap
  in `progress.json` it is `budget_exceeded`; past a 1 MiB log it is `error`.
  The kill takes the whole process group on Unix.
- `proof run` runs adapters in a `git archive` export of the head, not in a
  live worktree (`proof project` does not). No cited test asserts this.
- A budget can only refuse what the ledger records: a row that cannot be
  appended is reported. No cited test asserts this.

Proof: `proof_lane/tests/adapter_tests.rs`, for example
`a_run_that_ends_without_a_decision_and_reports_no_tokens_is_charged_the_cap`;
`progress_tests.rs`.
Detail: module comment of `proof_lane/adapter.rs`.
