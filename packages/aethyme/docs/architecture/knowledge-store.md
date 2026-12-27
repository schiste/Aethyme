# Authoritative domain store (#2472)

Last Updated: 2026-12-23

The graph-storage library exposes an experimental `knowledge` module.
No command automatically enrolls a repository. Only isolated clones may
publish with `AETHYME_KNOWLEDGE_K2=1`. Existing graph writer fences still
apply. Unset the variable to disable mutations. Keep the approved manifest
and all its referenced shards when rolling back.

A reader opens `.aethyme/knowledge/manifest.json` once. The manifest maps
stable domain IDs to SHA-256 digests of immutable `<digest>.jsonl` shards.
The SHA-256 of the entire manifest is the revision. The empty store has
revision `initial`. Each shard orders records by stable ID, including
the domain itself. Only intent records belong here. File splits alone
do not initiate a change. Profile data and outgoing links live with
their source. Validate the complete graph, parent chains, profile
identities and digests before use. To detect a replacement of both
manifest and shards, call `verify` with an independently reviewed revision.
Derive Git authorship from the reviewing commit externally.

Use `parse_request` for serialized input. The contracts crate supplies
the RFC 8785 integer profile, UTF-16 key ordering, duplicate rejection
and safe number limits. One UTF-8 object per line, LF terminated, without
null members. Requests and records have a 1 MiB bound. Shards have a
32 MiB bound. The manifest inherits the 4,096 entries per map limit.
Exhaustion stops publication and requires a reviewed format upgrade.

An optional `delivery.json` beside the manifest holds
[delivery rules](knowledge-service.md#delivery-rules). It is not a record and
is not covered by the revision.

A typed request binds expected revision, unique idempotency key and a
sequence of Create, Link, Amend, Transition or Propose changes. Dry-run
returns the semantic diff and planned bytes without taking the writer
lock. Actual writes take a nonblocking root directory lock, validate,
write changed shards, sync, then replace the manifest atomically. Use a
local filesystem supporting directory locks and atomic rename. Failure
before publication can leave unreachable shards. Retry the identical
request and key, including after an ambiguous final sync error. A repeated
key with a changed request fails. An unchanged link or profile is a no-op.
Never delete old generations while readers may use them. Fresh clones
need only the reviewed manifest and referenced shards.

From the repository root verify with
`packages/aethyme/scripts/with-host-capacity.sh --units 2 -- cargo test --manifest-path packages/aethyme/rust/Cargo.toml -p aethyme-graph-storage --lib knowledge`.
Fixtures exercise Unicode ordering, duplicate keys, unsafe integers,
interruption before publication, clone rebuild, direct edits, retries
and profile transitions. Use receipt bytes, records, diff length, duplicate
flag and serialization and reload microseconds as local measurements.
Count rejected requests separately. No activation before M0 and M1
Playground checks and the remaining K2 qualification gates.

## Three-way integration (#2481)

The K5 library narrows the lock described above to the final revision
comparison, manifest rename and sync. This is the sequence point relevant
to #2141. A writer never reserves a domain during a task. A competing writer
gets a busy or stale revision error. Reload, recompare, and use a new key
for a changed request. Retry an ambiguous outcome with the original key
and revisions.

CI and optional Git adapters supply three separately checked out trees
and trusted manifest digests to `knowledge::reconcile::integrate`.
Obtain the common ancestor externally. No Git merge driver or network
is required. Dry-run returns structural changes and conflict paths.
A missing receipt blocks publication. Resolve conflicts against the
candidate, which retains unrelated edits and prefers local values for
disputed fields. Validate the entire graph again before publishing.
The library treats edition, profile and evidence lists as atomic fields.
Conflicting criteria in one profile field require review. Cross-record
natural language contradictions still require independent review.

Only both `AETHYME_KNOWLEDGE_K5=1` and `AETHYME_KNOWLEDGE_K2=1`
allow integration writes. Leave unset before package qualification.
Rollback follows the manifest procedure above. Use the same test command
with filter `knowledge::reconcile` for offline and conflicting fixtures.
Capture compared IDs, independent decisions, conflicts, elapsed and
publication hold microseconds. The fixture does not establish starvation,
retry percentiles, precision or recall under live concurrency.

## Trusted native checks (#2482)

`knowledge::policy::evaluate` compares an independently verified base
snapshot and a proposed snapshot. For a stack the reviewed parent
is the base, even when the candidate supplies a new policy. The trusted
adapter supplies exact candidate identity, time, authenticated human
authorities, explicit approvals and current external proof bindings.
Never deserialize these from governed input. No review text, similarity
score or agent statement grants authority.

Only a nonempty scope with passing or inapplicable findings and explicit
narrow exceptions can proceed. Error and unknown results block. Route
review_required IDs to review. Exceptions require a named trusted
reviewer, nonempty reason, matching rule, target and subject and an
unexpired deadline. They can cover only policy findings. Protected
transitions and missing evidence always require direct resolution.
No CEL interpreter or inferred semantic rejection is used.

Run the graph-storage command above with filter `knowledge::policy`.
Count checked IDs and verdicts and record elapsed microseconds. The
fixtures provide positive and negative controls. False-block and
missed-violation rates require labeled Playground results. This library
does not activate product enforcement. Leave the K5 switch unset.
