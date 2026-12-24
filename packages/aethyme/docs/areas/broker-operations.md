# Area notes: coordinated operations

Last Updated: 2026-12-24

## A failed write

A coordinated write that exits non-zero is not proof that nothing changed:
unless a specific rule settles it, it is recorded `outcome_unknown` and later
writes it overlaps are refused until someone reconciles it.

Area: `aethyme-broker/src/operations.rs`, `operations/`, `host_operations.rs`.

- A new way to settle a failure as `failed` needs positive evidence that no
  effect landed. Reads, local Git commands and repeatable fetches are settled
  this way already; pushes and GitHub creates are checked against the remote.
- A declared `--effect` cannot lower what the broker inferred from the command.
- The host ledger is shared by the user's clones, so a `running` row left by a
  dead process blocks them too.

Proof: `aethyme-broker/tests/operations_e2e.rs`
`crashed_write_blocks_until_operator_reconciliation`,
`mixed_exact_destinations_remain_partial_and_write_blocking`.

Detail: `operations/push_and_coordinated.rs`, `operations/fetch_settlement.rs`.

## A result the database could not take

A known result is written to the outcome journal before the database, and the
journal is replayed before the write block is checked; keep that order, or a
busy database turns a finished write into a blocking unknown one.

Area: `aethyme-broker/src/operations/outcome_journal.rs`, `operations.rs`.

- A journal settles only the run whose identity it carries (operation, session,
  command digest, creation time, run nonce, process).
- With no journal, an interrupted write stays `outcome_unknown`.

Proof: `operations/outcome_journal/tests.rs`
`a_coordinated_write_replays_a_pending_journal_before_its_write_block_check`.

Detail: the module comment of `operations/outcome_journal.rs`.
