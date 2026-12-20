# Knowledge upgrade and rollback rehearsal

Last Updated: 2026-12-20

R9.1 (#2493) is disabled. [Repository upgrades](repository-upgrades.md)
and signed release manifests still govern production. The production
manifest requires a router and engine. Never substitute this rehearsal
for the signed installer or reinterpret its version-one manifests.

## Run in isolation

Select a broker session scratch directory for temporary output and run
the focused test in a prepared checkout with available host capacity.

```sh
packages/aethyme/scripts/with-host-capacity.sh --units 2 -- \
  cargo test --manifest-path packages/aethyme/rust/Cargo.toml \
  -p aethyme-broker --lib knowledge_upgrade -- --nocapture --test-threads=1
```

Tests use private temporary directories. The library entry point
`knowledge_upgrade::rehearse` additionally requires
`AETHYME_KNOWLEDGE_R9=1` and an explicit scratch parent. Unset the
variable to opt out. Neither path invokes a program from the fixture,
contacts a server, updates a real repository or follows an installer
path. Each dry run leaves its initialized fixture unchanged.

## What changes in the fixture

One synthetic canonical domain is read through the K2 loader. The old
engine cache remains opaque. The install health check rejects a mixed
pair and the session pin blocks replacement until the owner drains.
The proposed generation packages one router identity, schema versions,
a rebuilt graph and regenerated skill, hook, MCP and consumer descriptors
in a single image. These descriptors model bindings only. Production
renderers, signatures, executables and cross-version clients require
separate release validation.

The plan binds the old image, replacement and inventory by digest.
Space is checked before writes. The transaction copies and verifies
the old image, canonical files, identity and evidence before publishing
a journal. Uncommitted and unknown files are compared for equality but
excluded from the backup. A same-directory rename switches the complete
image. Old cache bytes remain available in the backup. The example
one-day grace deadline only reports eligibility and never runs GC.

## Failure and recovery

Reject skew, unavailable rebuilds, insufficient space or unverifiable
backups before switching. Recheck the approved plan, inventory, sources
and backup at recovery. Restore only over the reviewed candidate.
If another image appears, preserve it and stop. Repeated recovery over
the original is safe. Source drift requires reconciliation, never an
automatic overwrite. Tests inject interruptions immediately before and
after publication and run recovery twice. An explicit downgrade uses
the same verified restore path.

## Interpreting results

The matrix emits one record per scenario across 13 cases. Count
`outcome`, `backup_verified`, `surfaces_verified` and
`identities_preserved` by case. Record elapsed and recovery microseconds
and peak logical payload bytes. Physical disk high water remains null.
M0 spans are `knowledge_upgrade_rehearsal` and `knowledge_upgrade_recover`.
The previous release, pinned session, offline package, low space,
rebuild outage and crash boundaries are simulated. Production package
qualification, actual process interruption, live concurrency, cache
retirement and independent M1 Playground comparisons remain unmeasured.
