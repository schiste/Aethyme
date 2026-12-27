# Area notes: checkout retirement and parking

Last Updated: 2026-12-24

## Retiring a closed checkout

A process using the checkout, unknown process use, a failed snapshot, a live
artifact producer or somebody else's worktree lock is never overridden, not
even after the three-day deadline.

Area: `broker/retire.rs`, `broker/retire_deadline.rs`, `broker/retire/`,
`broker/snapshot.rs`.

- The order is fixed: scope checks, hard stops, snapshot, lifecycle claim,
  recheck under the claim, move into the trash.
- The recheck compares HEAD and the working-tree hash with the snapshot. A
  mismatch keeps the checkout and the next pass snapshots the new state.
- Only keeps routed through `deadline.transient` are overridden after three
  days. A code that `classify` does not list counts as obsolete, so give a new
  keep code its class.
- The snapshot is one ref, `refs/aethyme/snapshots/<session-id>`, holding
  index, untracked and working-tree state. Ignored files are never read, so
  they are discarded with the checkout.
- Adopted checkouts inside a broker pool go through the same lane,
  `retire_adopted_checkouts_after_days` after the close (default 3, 0 is off).
  They are proven from disk, have no deadline, and lose ignored files too.

Proof: `broker/retire_deadline/tests.rs` (`*_blocks_even_past_the_deadline`),
`broker/snapshot/tests.rs`.
Detail: `docs/architecture/checkout-lifecycle.md`.

## Parking an idle open session

Parking removes an idle open session's worktree. The snapshot omits ignored
files, so they are lost, and a close lane must never treat a dirty park as
clean.

Area: `broker/park.rs`.

- A snapshot is taken first; the session branch and snapshot refs are kept.
- A live holder elsewhere does not block the idle route. A process inside the
  checkout, a running gate, a live operation or any snapshot refusal does.
- A park that held unsaved work is restored only while the snapshot ref still
  names the envelope the park recorded.

Proof: the tests in `broker/park.rs`, for example
`the_pass_counts_each_refusal_and_parks_only_the_clean_session`.
Detail: `docs/architecture/checkout-lifecycle.md`, "Phase 4".
