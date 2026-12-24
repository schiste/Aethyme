# Area notes: storage and build artifacts

Last Updated: 2026-12-24

## What the ledger may delete

The storage ledger gives a top-level entry a class only by an exact name or
pattern in the kind of root that creates it; do not loosen a match to sweep
leftovers, because anything unmatched must stay listed and undeleted.

Area: `aethyme-broker/src/storage_ledger.rs`, `storage_ledger/`.

- A new kind of directory needs its own class, or it is never reclaimed.
- The ledger's sizes are measured by the detached worker with a deadline, not
  inside a command.

Proof: `storage_ledger/tests.rs`
`unclassified_entries_are_listed_and_never_deleted`.

Detail: `storage_ledger.rs`, `storage_ledger/evict.rs`.

## The producer marker

A managed-artifact producer's marker is deliberately not removed on drop,
because a crashed producer may leave children writing after its lock closes; do
not add cleanup that treats a free lock alone as proof of idleness.

Area: `aethyme-broker/src/artifact_use.rs`.

- A collector needs both the nonblocking exclusive lock and a complete, empty
  marker inventory.
- Clients that do not speak this protocol are unknown, and the module grants no
  deletion authority.

Proof: none named; read the module comment.

Detail: `artifact_use.rs`.

## Build output names

A directory name the broker may delete as build output belongs in the artifact
catalogue with a witness, and a name the unattended sweep may remove must be
marked for it; configuration cannot weaken a built-in entry.

Area: `aethyme-broker/src/artifact_catalog.rs`, `gc.rs`, `reclaim.rs`.

- A witness file is removed last, so an interrupted removal stays classifiable.
- A configured extra name is witnessed only by being non-empty.

Proof: `artifact_catalog.rs`
`configuration_cannot_weaken_a_built_in_witness`.

Detail: `artifact_catalog.rs`.
