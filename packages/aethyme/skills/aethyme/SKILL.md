---
name: aethyme
description: Use Aethyme's ranked text search (explore) for "where is X" when you
  do not know the name, plus broker and commit policy. The symbol-graph
  commands (callers, facts, dead-code, task context) are experimental.
---

# Aethyme Navigation

Use this skill for repository navigation and the broker and commit policy.
Load a reference only if needed. Pick by what you know:

- A name, path or string you know: `rg` (or a direct read).
- Only a description of the behavior: `explore` (below), a ranked text search
  of about 1-2 s that does not read the symbol graph.
- Callers, dead code, task packs: the symbol-graph commands (`graph`, `task`,
  `query`, `facts`, `analyze`) are experimental, not built by default, and
  low-recall (measured TypeScript caller recall 0.26). Their output is a lead,
  never evidence of absence. See `references/graph-task.md`.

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

`python -m src.cli ...` was removed and fails; use the `aethyme` binary.

## Lease Overlaps

Path leases (who edits which paths) never block edits, claims or submit: an
overlap is information. Build/cache slots (host resources) may make a command
wait. The session holder (task lease) refuses another process's state-changing
commands, never reads. Never edit another session's tree.

## Default Contract

Explore is a ranked text search. It is a navigation aid, not an authority: verify
every result against source. Skip it when `rg` or a direct read already answers.

1. One call for the common case. It prints the compact projection and the top
   2 verified source spans (at most 80 lines each):

```bash
"$AETHYME_BIN" explore --repo "$REPO" --request "<user request>" --format brief
```

2. When you need the JSON (audit, a deeper follow-up, or more than two spans),
   make one bounded Explore call instead, save it to a temp file, and print
   only the compact projection:

```bash
AETHYME_JSON="$(mktemp -t aethyme-explore.XXXXXX.json)"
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

4. If `safe_to_use_as_answer=false`, follow `verification_steps` and the top
   subsystem lanes as an investigation plan. A targeted `rg` for a name Explore
   surfaced is always fine. Do not run broad `rg`, `rg --files`,
   multi-file `sed`, or `rg -C` context dumps unless the top targets fail.

5. Escalate deliberately: one deeper call (`--depth 1/2/3`) beats several
   unrelated commands, and only when the last result lacked evidence to act.

## Checking telemetry coverage

For a trial, record a unique trace ID before each dispatch. Match observations
by trace, surface and stage before filtering by broker session. CLI and MCP
events can omit the session ID. Count missing, duplicate and failed outcomes
separately. Balanced internal counters alone cannot establish host coverage.
Keep known trial traffic separate from unclassified observations.

## Load References Only When Needed

- `references/explore.md`: depth, intent, trust/observability, retry rules.
- `references/graph-task.md`, `references/dead-code.md`: the experimental
  symbol graph (views, task packs) and its dead-code analyzers.
- `references/broker.md`: sessions, leases, gates, Git/GitHub coordination,
  publication, advisories, recovery.
- `references/policy.md`: commit format, branch and review practice, generated
  files and overrides, verifying the enhancement.

## When Not To Use Aethyme

- `rg`, a file read or an exact path lookup already answers the task.
- You hold one decisive result and need only narrow source verification.
- The task asks for eval baselines or prior reports as evidence; never use them.
