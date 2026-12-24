# Area notes: the graph schema

Last Updated: 2026-12-24

## Variant order is the wire format

Fragments are bincode, so `NodeKind` and `EdgeKind` are stored by position: a
variant added anywhere but the end of the enum shifts every later tag.

Area: `aethyme-graph-schema/src/kinds.rs` and `edges.rs`.

- The same positional encoding covers the other enums and struct fields that a
  fragment holds. A shape change is a format change for stored fragments.
- A fragment carries `Fragment::SCHEMA_VERSION`; a reader refuses any other.
- The discriminant tests compare tags with `ALL_NODE_KINDS` and
  `ALL_EDGE_KINDS`, so they pass if the list is reordered with the enum.

Proof: `aethyme-graph-schema/tests/determinism.rs`,
`node_kind_discriminants_match_all_node_kinds_index`.
Detail: `docs/architecture/graph-schema.md`.

## Node identity

A `NodeId` hashes repo, file path, symbol name and kind name, not the body: a
rename or move makes a new ID, and renaming a kind's name re-keys its nodes.

Area: `aethyme-graph-schema/src/identity.rs` and `identity/`.

- Inputs are length-prefixed BLAKE3, truncated to 128 bits.
- Definitions that share all four inputs get one ID; `Fragment::new` keeps one.
- Deserializing goes through `NodeId::parse`, which checks the shape and kind.
  It cannot check that the hash matches the inputs.

Proof: `aethyme-graph-schema/tests/identity.rs`, for example
`same_inputs_produce_same_node_id` and
`concatenation_attacks_are_distinguished_by_length_prefix`.
Detail: module comment of `identity.rs`.
