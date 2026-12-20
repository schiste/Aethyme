# Product profiles (K2.3, #2471)

Last Updated: 2026-12-20

This schema is a library only. Ordinary product paths do not invoke it.
Keep disabled until the package gates pass. Discard experimental derived
outputs to roll back. Never rewrite a source document to repair a profile.

| Data | Consumer and example |
| --- | --- |
| Resource id and revision | Join Node.profile to this record by stable node ID and authored revision, e.g. export requirement r1. |
| Edition language, edition, title, body | Documentation selects one translation, e.g. en / 1 / Export / Preserve Unicode. Unique language and edition pairs share identity. |
| Editorial | Approval queue uses Draft, InReview, Approved or Withdrawn. |
| Applicability | Default retrieval prefers Current over Planned and Historical. Keep historical decisions reachable through inverse Supersedes links. |
| Implementation | Delivery reporting distinguishes Unknown, NotApplicable, Unimplemented, Partial and Shipped. |
| Authority | Only approved, nonhistorical Normative material directs action. An unimplemented export requirement can still govern development. |
| Visibility | Retrieval takes the stricter of inherited domain and record visibility. A private strategy and a public requirement require distinct resources. |
| Provenance source and source_revision | Evidence lookup resolves spec.md at a declared revision. Git commit authorship is separate. |
| Actor, rationale, rejected_alternatives | Review distinguishes Human, Agent and Automation. Record the reason and any rejected alternative, e.g. lossy text export. |
| Evidence ID, resource_revision, implementation_revision, passed, visibility | Verification consumes checks for this exact revision pair. A current failure dominates. Stale or missing evidence cannot establish verification. Restricted receipts require a restricted resource. |
| Profiles | Optional tagged values. Planning consumes vision, principle, strategy, goal, metric, milestone and task. Discovery consumes persona, user problem and research. Delivery consumes feature, acceptance scenario, contract, decision and proposal. Learning consumes lesson, incident and evaluation. No goal is mandatory. |

From the repository root run
`packages/aethyme/scripts/with-host-capacity.sh --units 2 -- cargo test --manifest-path packages/aethyme/rust/Cargo.toml -p aethyme-graph-schema --lib knowledge::profiles`.
Validate before use. Reject duplicate editions, blank required fields,
invalid authority and visibility conflicts. Coverage counts resources,
source presence, optional adoption, missing required data and other invalid
records. Unknown profiles fail decoding. Record those failures separately
from validated samples. M0 storage bytes and timings and independent M1
Playground qualification remain necessary before activation.
