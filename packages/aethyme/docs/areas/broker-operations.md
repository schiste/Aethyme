# Area notes: coordinated operations

Last Updated: 2026-12-24

## A failed write

A coordinated write that exits non-zero is not proof that nothing changed:
unless a specific rule settles it, it is recorded `outcome_unknown` and later
writes it overlaps are refused until it is settled.

Area: `aethyme-broker/src/operations.rs`, `operations/`, `host_operations.rs`.

- Without a person, only these close an unknown Git row, at the write-block
  check: a fetch whose journal proves the provider finished and whose refs
  agree (`git_scopes::try_reconcile`); a push to the session's own branch or
  rescue ref, settled from the remote (succeeded at the proposed commit; failed
  if still at the old value ten minutes on with the provider proven gone); and
  a one-branch tracking fetch, closed as failed, also when the broker opens.
  Rescue rows also settle when their session is closed as abandoned.
  A replayed outcome journal records the known result.
- Anything else waits for `operations reconcile`.
- A new way to settle as `failed` needs positive evidence that no effect landed.
- A declared `--effect` cannot lower what the broker inferred from the command.
- The host ledger is shared, so an unknown remote Git write also blocks the
  user's other clones: a repository-wide one blocks their writes to that remote;
  a one-ref one blocks their writes to that ref and their repository-wide
  writes.

Proof: `aethyme-broker/tests/operations_e2e.rs`
`crashed_write_blocks_until_operator_reconciliation`,
`mixed_exact_destinations_remain_partial_and_write_blocking`. No cited test
covers the list of automatic settlements.

Detail: `operations/push_and_coordinated.rs`, `operations/git_scopes.rs`.

## A result the database could not take

A known result is written to the outcome journal before the database, and the
journal is replayed before the write block is checked; keep that order, or a
busy database turns a finished write into a blocking unknown one.

Area: `aethyme-broker/src/operations/outcome_journal.rs`,
`operations/push_and_coordinated.rs`.

- A journal settles only the run whose identity it carries (operation, session,
  command digest, creation time, run nonce, process).
- With no journal an interrupted write becomes `outcome_unknown`; the automatic
  settlements above may still close it.

Proof: `operations/outcome_journal/tests.rs`
`a_coordinated_write_replays_a_pending_journal_before_its_write_block_check`.

Detail: the module comment of `operations/outcome_journal.rs`.
