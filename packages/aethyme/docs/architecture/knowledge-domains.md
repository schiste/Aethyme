# Inactive K2 domains and identity (#2470)

Last Updated: 2026-12-20

Use knowledge::domains::Forest keyed by stable domain ID. A missing parent
field denotes a root. A parent ID with no matching domain fails closed.
Resolve from leaf to root. Effective visibility is the most restrictive
value and denied operations accumulate. Reparent through reparent to pin
prior restrictions, including when splitting a subtree into a separate root.
Only an independently authorized policy edit may remove pinned restrictions.

At creation, call allocate with a lowercase ASCII kebab slug and ten fresh
uniform random bytes from the host per attempt. It reserves a 50-bit Crockford
suffix, returns the retry count and stops after eight attempts. Persist the
complete ID. Never derive it again from a label or location. Call valid_id
on load. Pass only creations since the common ancestor to merge_created,
including both sides. Quarantine collisions, allocate a new ID for one
creation and reconcile all affected links before retrying. Keep tombstoned
IDs reserved.

Terms are per identity. Preferred labels are keyed by language. Scope lookup
to authorized IDs before resolving exact labels, aliases, historic names or
external IDs. Never choose a winner for ambiguous matches. Store Broader
edges once and derive narrower links through incoming. File moves update
only source ranges. A new domain home requires a separate explicit edit.

Use the serial schema test command in knowledge-schema.md. On Playground
qualification, record M0 indexing durations and lookup depth returned by
resolve, per-parent fan-out, allocation retries, ambiguous and unresolved
lookup counts and per-shard changed bytes before and after a move. Compare
sample and unknown counts under independent M1 review. These measurements
are pending. No runtime registration or activation. Keep the prior validated
view for rollback and preserve all authored IDs and policy history.
