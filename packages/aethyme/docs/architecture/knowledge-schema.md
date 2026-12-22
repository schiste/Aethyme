# K2 graph contract (#2469)

Last Updated: 2026-12-20

Inactive module aethyme_graph_schema::knowledge. No live reader or writer.
V2 uses snake_case JSON strings and rejects unknown fields. Enum declaration
order has no wire meaning. Check schema_version before decoding, then call
Graph::checked. On a decode failure or upgrade_client_and_rebuild_from_sources
update the reader and rebuild only the derived view with Graph::rebuild.
Never rewrite authored sources. Keep the last validated generation for rollback.
A repair_sources_and_rebuild result requires source review before retrying.

Intent represents declarations. Observed and experience records carry evidence
without overriding intent. Profile references pin an ID and revision. Line
numbers are inclusive and start at one. Partial nodes preserve unresolved
evidence. Each home references one domain when known.

Edges are directed from subject to object. Contains goes parent to child
(one parent), supersedes newer to older, derived_from result to input,
broader narrower to broader. These four relations are independently acyclic.
References, related, implements, verifies and supports allow many-to-many
links, including cross-domain links. Incoming traversal derives inverses and
preserves the qualifier. Identical edges are invalid.

Run from packages/aethyme with host capacity available

```sh
scripts/with-host-capacity.sh --units 2 -- cargo test --manifest-path rust/Cargo.toml -j1 -p aethyme-graph-schema --lib knowledge -- --test-threads=1
```

Audit reports validation microseconds, sample count, unsupported version,
dangling endpoints, cyclic relations and unresolved nodes by kind. Measure
decode and rebuild separately with M0 indexing start/terminal samples in the
calling process, recording serialized bytes and failure counts locally.
No production cost or Playground accuracy is inferred from unit controls.
Before activation replay the frozen M1 Playground workloads for each revision
and report observed coverage and unknowns. Keep disabled until K2 qualifies.
