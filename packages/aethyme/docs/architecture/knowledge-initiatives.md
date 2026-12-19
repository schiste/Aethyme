# Knowledge initiatives (K7.1, #2489)

Disabled pending K6 and K7 qualification. Only a trusted local caller
using `AETHYME_KNOWLEDGE_K7=1` may register an initiative against an open
session, then attach content with its current revision. Unset the switch
to roll back without deleting data. No external storage or network calls.

The broker metadata key `knowledge.initiative.v1.<session>` stores owner,
revision, objective, scope IDs, milestones, status, visibility, retention
class and artifact references. Metadata uses compare-and-set. Media lives
under the host-state `knowledge-media-v1` directory by repository,
visibility and SHA-256. Session scratch supplies only staging files.
A stale registration or crash can leave an unreferenced blob. Keep it
until a complete inventory can prove eligibility.

`Access` comes from trusted application policy. Set explicit clearance,
durable approval and maximum bytes. No production cap has been selected
before K3 measurements. The 1 MiB metadata and 2 KiB summary bounds limit
local records. Offline mode refuses uploads and permits explicit local
reads. A missing payload returns NotFound. A digest mismatch returns an
error before bytes reach the caller. Summary reports logical and unique
bytes and references only. Never include a raw payload in a prompt.

Spans are `initiative_register`, `initiative_attach`, and `initiative_read`.
Run `packages/aethyme/scripts/with-host-capacity.sh --units 2 -- cargo test --manifest-path packages/aethyme/rust/Cargo.toml -p aethyme-broker --lib initiative`.
The storage fixture uses tiny diagram, trace, screenshot and recording
stand-ins, duplicated recording bytes, a corrupt payload and a missing
file. Real media throughput, token savings, missing ratios and production
retention cost require independent Playground measurements.
