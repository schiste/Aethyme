# Area notes: retained collaboration data

Last Updated: 2026-12-24

## Reclamation blocks, it does not shrink

Collaboration GC must block when it cannot resolve what is retained, such as a
capture without an outcome, instead of treating the unresolved data as
unrooted; recover first, then plan again.

Area: `aethyme-broker/src/collaboration_gc.rs`, `collaboration_capture.rs`,
`collaboration_archive.rs`.

- Kept: what live contribution roots, reader leases and object pins reach.
- Captures hold the archive shared and `apply` holds it exclusively.

Proof: `collaboration_gc.rs`
`a_capture_without_an_outcome_blocks_reclamation_until_recovered`.

Detail: the module comment of `collaboration_gc.rs`.
