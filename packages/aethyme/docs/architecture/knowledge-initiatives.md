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

## Distillation (K7.2, #2490)

A registered initiative requires K5 and a fresh, passing submit. The
broker compares immutable manifests at base and candidate and stages a
closure with queue ID, head, candidate, finding IDs, revisions and source
lineage. Edit existing records before creating replacements. Entries with
known temporary references fail closed. Store skill suggestions as a
`skill:` proposal in draft or review. No suggestion installs or rewrites
a skill. This keeps proposal review distinct from #813 and #1807.

After submit, call `distill_initiative` with the current revision and
explicit media access policy. With no findings, supply a justification.
For an abandoned spike use the abandon option and a negative result before
abandoning. Finish checks the current branch and latest verified queue.
On stale evidence submit again, then distill. Repeating distillation with
the same binding is safe. Clearing K7 disables enforcement without erasing
lineage. No automatic promotion. The initiative tests cover missing and
transient justification, retry, head drift and preserving existing findings.

Spans `initiative_stage`, `initiative_distill`, `initiative_finish` track
latency. Count findings, consolidation and obligations in Playground review.
Accepted and corrected proposals and human review effort remain unknown.
