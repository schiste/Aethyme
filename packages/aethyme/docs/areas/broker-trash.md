# Area notes: checkout trash

Last Updated: 2026-12-24

## Moving a checkout into the trash

The deleter unlinks whatever is moved here. Retirement and parking save only a
Git snapshot, so ignored files are lost; other callers move only content that
is delivered, archived, regenerable or broker scratch.

Area: `checkout_trash.rs`; callers in `broker/cleanup.rs`, `broker/retire.rs`,
`broker/park.rs`, `broker/strip.rs`, `broker/scratch.rs`, `session_scratch.rs`
and `auto_cleanup.rs`.

- The move is a `renameat` inside the same pool; for a checkout, its Git
  registration is dropped too, and the branch ref is never touched.
- Only checkouts under a broker-owned pool are moved. A trash directory that is
  a symlink, foreign, open to others or missing its marker is refused.
- The deleter removes only entries the broker recorded, with their device and
  inode re-checked. Unrecorded entries are counted and left alone.
- Tree removal never follows a symlink and never crosses a mount point.

Proof: unit tests in `checkout_trash.rs`, for example
`unrecorded_entries_are_left_alone`,
`a_symlink_inside_a_trashed_tree_is_not_followed` and
`a_foreign_or_symlinked_trash_is_refused`.
