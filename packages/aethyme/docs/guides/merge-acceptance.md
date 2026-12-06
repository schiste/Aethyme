# Merge acceptance

Last Updated: 2026-12-06

A repository can require the coordinated GitHub merge command to find local
submission and review evidence before it runs. The names come from the
repository. Aethyme checks the records produced by the gate runner and review
router.

For example, if the repository has an always-selected gate called
`local-preflight` and a review dimension called `code`:

```toml
[merge_acceptance]
required_gates = ["local-preflight"]
required_reviews = ["code"]
```

Either list can be empty or omitted. Put always-required names in these lists.
Review routing and gate selection remain separate. A path-scoped gate that did
not run has no pass receipt. A review waived, still running, or completed for
another head cannot satisfy a required dimension. The repository's review
schedule determines whether the review must also match the base. With
`head_and_base`, the merge requires the live target tip to be an ancestor of
the reviewed head and to match the base recorded on the review request.
Completion attests the head commit, and this ancestry check proves that the
reviewed checkout included the base. If the target advances outside that
ancestry or the request names an older base, update the PR branch against the
live target, then request and complete the review for the new head. The ledger
stores one request per head and dimension.

The broker reads policy from the live provider base branch tip for the default
branch. GitHub can retain an earlier pull request base OID after that branch moves. For other branches in repositories with a locally known upstream
default, it uses the fetched default's committed policy. Refresh that ref
before relying on the policy for a stacked pull request. Committing proposed
policy to an agent branch does not update the fetched default's policy.

For gates, run `broker submit --session <id>` from the PR's session worktree.
Use the same session for the merge. The broker compares the latest receipt for
that head against both provider commits and the locally simulated merge tree.
The ordinary submit command verifies against the fetched default branch.
If a stacked PR targets a different commit, retarget it through the broker
after its parent lands, then submit it against the current base.
Use squash or merge when requiring gate receipts. For reviews, run the router
against provider evidence and record completion in the review ledger before
attempting the merge.

This check runs in the broker's GitHub lane before the provider write.
The broker reads the head and base again after acquiring the write lane
and refuses if either has changed. GitHub's
head constraint protects the reviewed head, while GitHub branch protection or
a merge queue must enforce the current base and required evidence on the
server. A base can move after a local observation, and actors outside this
broker can use other merge paths. The review ledger is local broker evidence,
so the operator must control which processes can write it.

## Playground evaluation

Run the public CLI against a disposable Git repository and local provider
stand-in. The evaluation checks that the broker refuses a missing or stale
review, accepts an exact passing review, and ignores policy removal proposed
in the pull request head. It writes command receipts and a versioned JSON
summary with the tested binary digest and timings.

```bash
python3 packages/aethyme-eval/benchmarks/performance/broker_merge_acceptance.py \
  --binary /absolute/path/to/aethyme \
  --output /absolute/path/to/new-playground-evidence
```
