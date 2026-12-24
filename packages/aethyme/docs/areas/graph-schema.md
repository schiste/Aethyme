# Area notes: the graph schema

Last Updated: 2026-12-24

## Variant order is the wire format

Fragments are bincode, so `Node` and `EdgeAttributes` variants are stored by
position: one added anywhere but the end of its enum shifts every later tag.

Area: `aethyme-graph-schema/src/node.rs`, `edge_struct/attributes.rs`,
`kinds.rs` and `edges.rs`.

- The same positional encoding covers the other enums and struct fields that a
  fragment holds. A shape change is a format change for stored fragments.
- The comments in `kinds.rs` say to append at the end of a category group. For a
  group that is not last, that is mid-enum.
- A fragment carries `Fragment::SCHEMA_VERSION`; a reader refuses any other.
- No test pins the order of `Node` or `EdgeAttributes`, though a comment on
  `Node` says `tests/node_enum.rs` does. The discriminant tests only compare
  `NodeKind` and `EdgeKind` with their `ALL_*` lists.

Proof: none for the `Node` or `EdgeAttributes` order; `tests/determinism.rs`
pins the `NodeKind` and `EdgeKind` tags and the bytes of one `Function`.
Detail: comments on `Node` in `node.rs`.

## Node identity

A `NodeId` hashes repo, path, kind name and symbol name, so renames re-key it.
Some names embed a line (`DocSection`, `Comment`), so edits above them re-key
those too.

Area: `aethyme-graph-schema/src/identity.rs`, `identity/` and the node types
that build symbol names.

- A `Comment` name also holds a hash of its text.

- Inputs are length-prefixed BLAKE3, truncated to 128 bits.
- Definitions that share all four inputs get one ID; `Fragment::new` keeps one.
- Deserializing goes through `NodeId::parse`, which checks the shape and kind.
  It cannot check that the hash matches the inputs.

Proof: `aethyme-graph-schema/tests/identity.rs`, for example
`same_inputs_produce_same_node_id` and
`concatenation_attacks_are_distinguished_by_length_prefix`.
No cited test shows what an edit to a body or to the lines above does.
Detail: module comment of `identity.rs`.
