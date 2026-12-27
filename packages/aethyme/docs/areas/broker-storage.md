# Area notes: storage and build artifacts

Last Updated: 2026-12-24

## What the ledger may delete

In host state, host cache and storage roots, the ledger classes a top-level entry
only by a known name or pattern; do not loosen a match to sweep leftovers,
because unmatched entries there are listed and not evicted.

Area: `aethyme-broker/src/storage_ledger.rs`, `storage_ledger/evict.rs`.

- In worktree roots every entry is classed (worktrees or quick-test pools).
- A new kind of directory needs its own class, or ledger eviction never
  reclaims it. The max-age step (`artifact_age.rs`) also removes Cargo targets
  and empty leftover roots that ledger eviction does not reach.
- The detached worker measures; `storage run` does it in the foreground.

Proof: `storage_ledger/tests.rs`
`unclassified_entries_are_listed_and_never_deleted` (host state).

Detail: `storage_ledger.rs` `classify`.

## The producer marker

A managed-artifact producer's marker is deliberately not removed by `Drop`,
because a crashed producer may leave children writing; a free lock alone is not
proof that a checkout is idle.

Area: `aethyme-broker/src/artifact_use.rs`, `artifact_use_inventory.rs`,
`artifact_use_reconcile.rs`.

- Auto cleanup, the gc sweep and `gc apply` take the strict reclaimer
  (exclusive lock, no marker).
- Explicit cleanup, the idle strip, session close and retirement may pass a
  `running` marker whose producer and process group are proven gone. Parking may
  also pass a quiet `pre_dispatch` one, relying on its own process and open-file
  check.
- Taking a reclaimer removes no marker; reconciliation removes them, under
  proof.

Proof: `artifact_use.rs`
`an_exited_producer_marker_does_not_keep_an_idle_checkout`,
`a_live_process_group_keeps_a_marker_whose_leader_is_gone_or_reused` (what
passes and blocks; none for `Drop`, read the module comment).

Detail: `artifact_use.rs` `reclaim_past_exited_producers`.

## Build output names

The gc sweep, reclaim plans and primary-checkout cleanup take build-output names
from the artifact catalogue, but auto cleanup and the idle strip also have lists
of their own; change each list a new name should reach.

Area: `aethyme-broker/src/artifact_catalog.rs`, `broker/strip.rs`.

- A built-in name the sweep may remove keeps its built-in witness. Configuring a
  review-only name such as `build` or `dist` makes it sweepable, witnessed only
  by being non-empty.
- The unattended sweep removes a witness file last; reclaim does not promise it.

Proof: `artifact_catalog.rs` `configuration_cannot_weaken_a_built_in_witness`,
`generic_names_are_reviewed_only_unless_configured`; `gc.rs`
`an_interrupted_removal_stays_the_build_cache_it_was`. None for which lane reads
which list.

Detail: `artifact_catalog.rs`.
