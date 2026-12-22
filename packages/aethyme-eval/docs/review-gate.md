# Independent review and development audits

Run these offline under an evaluator-controlled account and store the inputs and
outputs in an evaluator-owned directory. The caller must enforce isolation,
permissions and the ordering of freezes, review and candidate execution.
These commands validate records and content pins, never authenticate a human
identity or grant a release decision. They emit aggregate review and audit
metrics, plus development-only group identifiers in selection plans.

## Independent review (E04)

```sh
python -m aethyme_eval.retrieval.review_gate registration.json manifest.json labels.json freeze.json --source-manifest snapshot-manifest.json
```

All inputs are JSON except the source manifest whose exact bytes are hashed.
Register the permitted Playground snapshot and its commit; inspect and confirm
the proposed draft questions against that revision before use. Pin the source
manifest and case inventory by SHA-256. Registration fields:

- `playground`, `revision` (40 lowercase hex), `source_manifest_sha256`,
  `manifest_sha256`, `permitted_snapshot` (boolean) and
  `permission_reference` (external permission record).
- `categories` (distinct category names), and `required_slices` (objects with
  `split`, `slice` and `denominator`). Explicitly enumerate every applicable
  slice of the intended independent evaluation using the approved matrix,
  including required domain and scenario strata. Denominators are `all`,
  `positive` and `negative`; slice names can be `all`, categories or case tags.
- `selection_rule` must be `first_matching_reserve_by_id`, frozen before outputs.

The case manifest repeats the three source pins `playground`, `revision`,
`source_manifest_sha256` and contains a `cases` list. Each record has `id`,
`group` (underlying task-group identifier), `author`, `category`, `split`
(`development`, `heldout`, or `operator`), `slices` (list of strings),
`reserve`, `eligible` (booleans) and `exclusion_reason` (nonempty only when
ineligible). Assign paraphrases and shared decisions to the same group.
Group members must share their split, category, slices and reserve status.
The first eligible ID per group is selected. If a primary group has no
eligible member, select the first remaining eligible reserve group in the same
split, category and slices, ordered by representative ID. No outcome is used.
Each registered category needs six distinct reserve groups. Repeated prompts
and unused reserve groups do not increase independent sample size.

Before review, add `questions_sha256` to registration and generate worksheets
from the exact private, ungraded question inventory (list of records containing
only `id` and `question`) inside evaluator custody.

```sh
python -m aethyme_eval.retrieval.review_gate_packet registration.json manifest.json questions.json --source-manifest snapshot-manifest.json > reviewer-packet.json
```

The packet has no prior judgments or candidate output. Copy the worksheet
separately to each reviewer in protected storage. Give each reviewer a packet
containing only the question, pinned source and ungraded worksheet. Keep candidate outputs and previous reviews
inaccessible. `labels.json` is a list of objects with `id`, `reviews` (two
objects each with `reviewer`, `blinded: true`, `judgment`) and optional
`adjudication` in the same shape. A judgment is null for unknown, or contains:

- `answerability` (`positive` or `negative`), `revision`,
  `expected_outcome` (nonempty text).
- `grades` (span ID to integer relevance grade from 0 to 3),
  `sufficient_sets` (alternatives of complete supporting span lists),
  `forbidden` and `stale` (span-ID lists). A negative judgment has no
  positive sufficient set. Each supporting ID must have a positive grade
  and cannot be forbidden or stale.

A disagreement remains unknown unless an independent third reviewer
adjudicates. Duplicate labels or dependent reviewer IDs invalidate the record.
Names represent externally established identities. No tool can certify a
reviewer's blindness from a boolean assertion alone.

After independent review, a human operator records external sign-off in
`freeze.json`: `registration_sha256`, `manifest_sha256`, `labels_sha256`,
`operator` (independent of authors/reviewers), `decision: "signed_off"`
and `external_attestation_reference`. Record the authentic external reference;
the tool only verifies the corresponding hashes and independence fields.
A missing sign-off, local-only diagnostic source, unknown selected group, or
applicable slice below 30 distinct eligible groups blocks eligibility.
The reported count is the number of tasks eligible for independent paired
measurement, with observed complete pairs verified by the later evaluator.
Unknown and exclusion counts plus initial agreement are reported separately.
Exit 0 means the supplied records pass this gate, 1 means incomplete evidence,
and 2 means invalid records or pins. No labels or question text are exported.

## Development shortcut and random audit (E09)

First freeze the development inventory, budget and seed before viewing current
results. The inventory is a list of objects with unique group `id`,
`split: "development"`, `workflow`, `slices` (tags), `previous_failure`
and `targeted_dispute` (booleans). Each group represents one distinct task.
Selection rotates workflows and prioritizes previous failures within each;
a seed-based SHA-256 ordering breaks ties reproducibly.

```sh
python -m aethyme_eval.retrieval.audit_sample select inventory.json --budget 6 --seed 2464 > selection.json
python -m aethyme_eval.retrieval.audit_sample audit inventory.json predictions.json --audit-size 5 --seed 941 > audit.json
python -m aethyme_eval.retrieval.audit_sample assess inventory.json selection.json audit.json results.json
```

Run the complete development suite periodically regardless of shortcut
selection. Both prediction and result files contain one row per frozen group:
`id`, `regression` (full suite verifier outcome), `shortcut_regression`
(selected group only), `judge_success` (automated judge outcome),
`human_success` (independent human adjudication) and `critical` (boolean).
Four outcome fields are boolean or null/unknown. Fill human outcomes only
after freezing predictions and audit selection. Random audit samples up to
the requested size from each workflow and predicted-success/failure class,
using a separate deterministic ordering. Targeted disputes are independently
reported; overlap with the random audit is possible by chance. Neither
dispute status nor human outcomes influences the random selection.

Compare shortcut results against the complete development inventory. Missing
regression outcomes, shortcut unknowns, false alarms, missed full-suite
regressions and critical misses are explicit. Any critical miss disables the
shortcut and exits 1. Random-sample judge errors and targeted disputes are
reported separately by workflow and declared slice, broken down by prediction
class. Rates describe the reviewed sample within each class; unequal stratum
sampling and missing judgments may affect population inference. They are
diagnostics and do not satisfy the R9 quality threshold or establish release
readiness. Collect missing adjudication and review critical disputes outside
the automation. Exit 2 indicates invalid or incomplete input inventory pins.
