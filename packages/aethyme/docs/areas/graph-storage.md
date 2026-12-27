# Area notes: graph storage

Last Updated: 2026-12-24

## Who may write the graph

Direct graph writers refuse a linked worktree, a broker-managed checkout or one
with `.aethyme/broker.db`; only the reviewed `aethyme graph refresh` writes
there. Otherwise use an isolated clone.

Area: `aethyme-graph-storage/src/write_guard*` and `disk*`.

- No environment variable lifts the refusal. No cited test asserts that.

- Fragment, index shard, manifest and bootstrap writes all check first.
- Output paths may not leave the repository or pass through a symlink.
- The check is not an atomic lock against a process that swaps a parent
  directory while the write runs.

Proof: tests in `write_guard.rs`.
Detail: doc comments on `ensure_isolated_graph_write` and `ensure_output_path`.

## Old fragments

A fragment has no migration path: a reader refuses another `schema_version`, and
bytes it cannot decode are an error, so after a layout change re-index from
source.

Area: `aethyme-graph-storage/src/binary.rs` and `fragment.rs`.

- Fragments are bincode, which carries no field names, so an added field or a
  reordered variant changes how old bytes decode.
- Change `Fragment::SCHEMA_VERSION` with any such layout change.

Proof: `tests/fragment_binary.rs`, `read_rejects_unknown_schema_version`.
Detail: doc comment on `read_fragment_bytes`.
