# Area notes: checkout trash

Last Updated: 2026-12-24

## Moving a checkout into the trash

Only move a checkout here once every byte of it is already in Git, in a
verified recovery archive, or in catalogued regenerable output: the host
deleter unlinks whatever was recorded.

Area: `checkout_trash.rs`; callers in `broker/cleanup.rs`,
`broker/retire.rs`, `broker/park.rs`, `auto_cleanup.rs` and `gc.rs`.

- The move is a `renameat` inside the same pool plus dropping the Git
  registration, so the caller never pays for the tree walk. The branch ref is
  never touched.
- Only checkouts under a broker-owned pool are moved. A trash directory that is
  a symlink, foreign, open to others or missing its marker is refused.
- The deleter removes only entries the broker recorded, with their device and
  inode re-checked. Unrecorded entries are counted and left alone.
- Tree removal never follows a symlink and never crosses a mount point.

Proof: unit tests in `checkout_trash.rs`, for example
`unrecorded_entries_are_left_alone`,
`a_symlink_inside_a_trashed_tree_is_not_followed` and
`a_foreign_or_symlinked_trash_is_refused`.
