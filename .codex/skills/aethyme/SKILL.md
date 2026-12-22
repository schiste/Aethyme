---
name: aethyme
description: Use Aethyme's high-level Explore intents, current repository
  analyzers, and code graph for navigation, caller tracing, derived facts,
  dead-code analysis, and task context.
---

# Aethyme Navigation

Use this skill for repository navigation, task localization, caller tracing,
dead-code analysis, graph context, compact task packs, and the repository's
broker and commit policy. Start with this contract; load a reference only if
the first result is insufficient.

## Knowledge changes

Whenever you build, curate or change a product knowledge layer, open the
handoff with a short summary in plain language. Include it even when work is
partial or the change only affects retrieval or enforcement.

- **Intent** — What outcome should change, for whom, and why?
- **Rules** — State each material rule once. Say when it applies, what must
  happen, and any exception. Mark proposals, approved policy and observed
  behavior separately. Say explicitly when no rule changed.
- **Evidence and gaps** — Point to the source and a check of the expected
  behavior. Flag contradictions, missing evidence and decisions still needing
  approval. Never infer approval from a passing check.

Group rules by intent. Check for duplicates and conflicting scope before
reporting. Keep the summary short enough to review before implementation
details. For a larger change, use one row per intent.

For automatic retrieval, report what the agent actually received. Compare
the hook’s ordered citations with a direct brief for the same full question
and catalogue revision. Repeat it to check duplicate suppression. Report
agreement separately from relevance, grounding and human approval.

For ranked retrieval, report first-result relevance and the precision ceiling
allowed by the frozen judgments at the chosen cutoff. Flag questions that
lost relevant results. Time changed and repeated prompts separately on the
same checkout, checking the recorded delivery mode before counting a pair.

Score the first visible citation slots separately from the first distinct
source paths. Report repeated slots and unjudged results. Once individual
failures guide a ranking change, use that set for regression checks only.
Reserve a fresh, independently judged set for release qualification.

When timing a persistent reader, check exact ordered citations and statuses
against one-shot requests at the same revision. Report queue delay separately
from service time and name the worker count. A subsequent read in one process
tree does not prove that the agent used the cited evidence.

Before setting a precision target, compute the best possible result under
the frozen labels. With one credit per relevant path, each query can earn
at most min(k, distinct relevant paths) credits across k visible slots.
Report unjudged slots and the ceiling. Preserve complementary spans when
testing duplicate suppression. Keep the original judgments frozen.

## Setup

```bash
AETHYME_BIN="${AETHYME_BIN:-aethyme}"
REPO="$PWD"
```

For direct shell commands in a broker session, obtain `scratch_dir` from the
session's start or status JSON and set it explicitly before using it for build
or temporary paths. `AETHYME_SESSION_SCRATCH_DIR` is supplied to commands run
by the broker; do not assume it is exported in an independent shell. Check it
is nonempty before appending a suffix, so an unset value cannot select `/target`.

A `--session` argument identifies a broker session; it does not change the
command's current directory. Run session-bound mutations from that session's
registered worktree. In particular, `broker commit` refuses before invoking
Git when called from the primary checkout.

Important: `python -m src.cli ...` was removed — the Python CLI no longer
exists, so that spelling fails outright. Use the `aethyme` binary for
graph, task, facts, intents, analyze, enhance, and Explore.

## Lease Overlaps

Overlaps with another session's explicit lease are advisory unless the
repository's `[promote]` config in `.aethyme/config.toml` makes them refusals. An
accepted claim with warnings permits work in your own session. Inspect overlaps,
reconcile before merging, and resolve refusals; never edit another session's tree.

## Git Fetch Efficiency

Avoid routine fetches. `broker start` refreshes the session baseline, and
`broker push` can reuse a successful default-branch fetch for 60 seconds or
skip it when its remote check proves the branch has not moved. Do not fetch
that same default branch just before push unless the task needs a fresh ref.

When a fetch is needed, ask for the smallest transfer that can do the job:
reuse local refs, combine needed refs into one fetch with exact refspecs, and
prefer `--filter=blob:none` when the checkout is configured for partial clone
and the server supports filtering. Use `--depth=1` only in an isolated,
disposable clone when the task needs the tip but no ancestry. Never shallow
fetch a shared Aethyme checkout. Request full history, blobs, or tags only
when the task needs them, and state which operation requires the extra data.

Brokered plain `git fetch` defaults to `--quiet --no-tags`; those defaults
reduce output and implicit tag transfer, but do not limit refs or history.
Explicit output or tag options keep their requested behavior.

## Default Contract

Explore is a navigation aid, not an authority: every result is verified against
source before it is relied on. It is most useful for "where is X" questions;
skip it when a direct read or a tiny grep already answers the task.

1. One call for the common case. It prints the compact projection and the top
   2 verified source spans (at most 80 lines each):

```bash
"$AETHYME_BIN" explore --repo "$REPO" --request "<user request>" --format brief
```

2. When you need the JSON (audit, a deeper follow-up, or more than two spans),
   make one bounded Explore call instead, save it to a temp file, and print
   only the compact projection:

```bash
AETHYME_JSON="$(mktemp -t aethyme-explore.XXXXXX)"
"$AETHYME_BIN" explore --repo "$REPO" --request "<user request>" --format answer-json --show-observability --depth 0 > "$AETHYME_JSON"
"$AETHYME_BIN" explore-summary --from "$AETHYME_JSON"
"$AETHYME_BIN" verify-targets --repo "$REPO" --from "$AETHYME_JSON" --max-targets 2 --max-lines 80
```

   Inspect only: `safe_to_use_as_answer`, `trust_policy`, `subsystems`,
   `top_verification_targets`, `verification_steps`, and
   `observability.readiness`.

3. Use the returned spans first. If still unverified, read one missing line range
   at a time. Keep each manual command under about 120 output lines / 20k chars
   and the whole post-Explore source verification under about 200 lines.

For analysis-envelope consumers, verify how a pinned profile ID is resolved and
how its producer manifest is bound to the source, generation and fragment
digest before result paths are consumed. A parseable profile ID is only a
claim; trace the consumer's check and state its limits.

4. If `safe_to_use_as_answer=false`, follow `verification_steps` and the top
   subsystem lanes as an investigation plan. Do not run broad `rg`, `rg
   --files`, repository-wide grep, multi-file `sed`, or `rg -C` context dumps
   unless the top targets fail. When a file inventory is necessary, scope it to
   the relevant docs area; exclude
   `packages/aethyme/docs/architecture/local-v3-qualification/` by default
   because it contains large archived run artifacts. Include it only when those
   artifacts are the subject of the investigation.

5. Escalate deliberately. Prefer one deeper Explore call over several unrelated
   commands. Use `--depth 1/2/3` only when the previous result did not provide
   enough evidence to act.

## Checking telemetry coverage

For a trial, record a unique trace ID before each dispatch. Match observations
by trace, surface and stage before filtering by broker session. CLI and MCP
events can omit the session ID. Count missing, duplicate and failed outcomes
separately. Balanced internal counters alone cannot establish host coverage.
Keep known trial traffic separate from unclassified observations.

## Load References Only When Needed

- `references/explore.md`: depth, intent, trust/observability, retry rules.
- `references/graph-task.md`: graph views, task scope, context/prompt packs.
- `references/dead-code.md`: usage-boundary, public API, facts, ambiguity.
- `references/broker.md`: sessions, leases, gates, Git/GitHub coordination,
  publication, advisories, recovery.
  For GitHub writes, the broker supplies `gh` and the repository; put
  `issue create` (or other `gh` args) after `--` without a leading `gh` or
  a second `--repo`.
- `references/policy.md`: commit format, branch and review practice, generated
  files and overrides, verifying the enhancement.

## Generated Guidance Refresh

`aethyme deploy plan` plans shared enrollment, not a generated-only deploy
inside a session worktree; its unchanged entries do not prove that such a
deploy will leave those files unchanged.

A generated-only deploy can rewrite existing skill and reference files as well
as version stamps. Claim the paths it may change before running the broker guard,
then inspect the complete diff; preserve maintained guidance that the generator
would remove and retain only the intended refresh.

When invoking deploy through `aethyme broker advanced exec` from outside the
session worktree, pass the session worktree path explicitly: caller-side `$PWD`
expands before broker dispatch. Confirm the deploy output names that worktree.

## When Not To Use Aethyme

- A simple file read, exact path lookup, or tiny grep already answers the task.
- You already have one decisive Aethyme result and only need narrow source
  verification.
- The task asks for eval baselines, prior reports, or generated reference
  artifacts as evidence; those must not be used for benchmark answers.
