# Private reviewer worksheet intake

Run this offline in evaluator custody after freezing the registered question
inventory and pinned source, and after independent blinded human review. Keep
all worksheets, adjudications, labels and attestation records in protected
storage inaccessible to candidate agents. The intake generates the existing
`labels.json` shape consumed by [the independent review gate](review-gate.md#independent-review-e04).
It leaves external sign-off to the human operator. Review identities and
blindness must be independently established before invoking the command.

Each completed UTF-8 CSV uses this exact header, including the adjudication
file. Join by `id` and preserve the original question, proposed revision and
independence group exactly. Row order is irrelevant.

```csv
id,question,proposed_revision,applicable,independence_group,answerability,grades,sufficient_sets,forbidden,stale,expected_outcome,notes
```

- Both reviewers cover the entire registered inventory independently.
- `applicable` is `yes` or `true` for a registered eligible case and `no`
  or `false` for a registered ineligible case. For ineligible cases, enter
  an explicit rationale in `notes` and leave judgment fields blank. A proposed
  applicability or independence-group correction needs resolution against a
  new frozen registration before intake.
- Eligible rows use `positive` or `negative` answerability and an explicit
  expected outcome. Enter `grades` as a JSON object mapping span IDs to
  integers 0–3. Enter `sufficient_sets` as JSON alternatives (arrays of
  nonempty span-ID arrays), or `[]` for a negative judgment. Enter
  `forbidden` and `stale` as JSON string arrays, using `[]` when empty. These
  four JSON cells must be present. Standard CSV quoting applies to JSON cells.
- An independent third reviewer must provide one complete row in the same
  format for every disagreement, including a difference in expected outcome.
  The human operator gives the adjudicator the pinned question and source and
  preserves independent review. An adjudication file with just the header
  suffices when every eligible judgment agrees. Omit `--adjudicator` if none
  was required. Keep notes with their original worksheets.

From `packages/aethyme-eval`, with `D` set to the protected evidence directory,
substitute the actual independently established identity IDs below. The operator
flag records their confirmation of authentic human independent blind review.

```sh
export PYTHONPATH=src
.venv/bin/python -B -m aethyme_eval.retrieval.review_intake \
  "$D/registration.json" "$D/manifest.json" "$D/questions.json" \
  "$D/snapshot-manifest.json" "$D/reviewer-a.csv" "$D/reviewer-b.csv" \
  "$D/adjudication.csv" --reviewer-a "$REVIEWER_A" --reviewer-b "$REVIEWER_B" \
  --adjudicator "$ADJUDICATOR" --operator "$OPERATOR" \
  --attest-independent-blind-review --output "$D/labels.json"
```

The command writes a new private output file (mode 0600) without printing
labels. Exit 2 indicates invalid or incomplete inputs or output collision. It
requires exact question and manifest pins, distinct worksheet files, unique
case IDs, globally distinct identities for authors versus reviewers,
adjudicator and operator, and resolutions for every eligible case. It cannot
authenticate the identities, verify the supplied judgments against the source,
or decide release readiness. The human operator checks the original evidence
and independently records the external sign-off with hashes as described in
the review-gate guide. Run the existing gate against that signed record.
