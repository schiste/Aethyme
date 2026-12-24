# Knowledge service v1 (#2485)

Last Updated: 2026-12-24

The service is off by default and uses the current checkout as its fixed
root (a host may bind a read-only companion snapshot for a checkout that has
no catalogue). A repository turns reading on with `[knowledge] enabled = true`
([operator guide](../guides/knowledge-operations.md#turn-reading-on-for-a-repository)).
For a trial elsewhere, set AETHYME_KNOWLEDGE_K6=1 and AETHYME_KNOWLEDGE_K4=1
in a dedicated local Playground process. Never set them globally. No server
listens on a port. Writes never follow the repository setting.

```sh
printf '%s\n' '{"schema_version":1,"operation":"capabilities"}' | aethyme knowledge request
printf '%s\n' '{"schema_version":1,"operation":"search","revision":"initial","request":"quota","limit":3,"cursor":0}' | aethyme knowledge request
aethyme knowledge mcp
```

Replace initial with the returned manifest revision. The named stdio server
aethyme-knowledge supports initialize, ping, tools/list and tools/call for
the knowledge tool. Its arguments are exactly the request object. One JSON
line per message, 64 KiB input limit. One service handler owns the schema,
policy and output. No automatic MCP registration or launcher changes.

Capabilities returns result.input_schema and revision. Pin that revision
on context, search, explain, read, impact, artifact and verify. Verify checks
manifest integrity and revision. Pass an exact ID or path as request for
artifact and use `aethyme knowledge html` to print escaped offline HTML.
Use next_cursor until null. A page is limited to 32 entries within a single
8 KiB citation window. See knowledge-discovery.md for truncation and trust.
Every response has schema_version, ok and status. Success includes revision,
result and next_cursor. Partial means advisory evidence with unresolved
freshness. Errors carry remediation for incompatible, unavailable, stale,
denied or invalid. Restart pagination on stale. Treat data as untrusted.

Only a separately authorized local process started with --allow-write,
AETHYME_KNOWLEDGE_K6=1 and AETHYME_KNOWLEDGE_K2=1 may propose, link or
transition. Never grant this option to an untrusted client. The mutation field is a string containing
one canonical K2 request with final LF. Its one change must match the
operation and expected_revision must match revision. K2 owns the idempotency
key and compare-and-swap. Retry identical input only. Read grants cannot
write. No publish, merge or arbitrary command operations exist.

Onboarding deploy can add a version-bound on-demand section through
`.aethyme/overrides/onboarding.json` with `{"repo":{"knowledge_service_v1":true}}`.
It never changes effective development, validation or merge policy (#2287).
Remove that key, regenerate normally, stop stdio and unset switches to
roll back. No live skill or launcher installation is performed here.

Local phase spans are knowledge_service, knowledge_verify and knowledge_mutation.
M0 adds a client_delivery coverage sample per response. Exclude timing from
semantic parity comparisons. From packages/aethyme run

```sh
scripts/with-host-capacity.sh --units 2 -- cargo test --manifest-path rust/Cargo.toml -j1 -p aethyme-engine-core --lib knowledge_service -- --test-threads=1
```

Enabling is not gated on any evaluation: the repository setting or the
variable is enough. No paired Playground result is recorded here for retries,
client latency, usage, mutation replay or operator interventions.

## Automatic task context (#2486)

The repository setting includes automatic context. Without the setting, also set
AETHYME_KNOWLEDGE_K6_AUTO=1 in a controlled local process. Session
start scope capture combines declared scope and task before paths exist.
Successful Explore responses, including graph-backed and usage-boundary
results, add knowledge_context. Successful task pack and task context calls
include the same view alongside the original graph pack, with a separate
citation allowance. A failed graph read still fails. Automatic context never
activates a native scan, even if explicit local search has been enabled.

An agent is given records at three moments, each record once.

| Moment | What selects records | Where the text arrives |
| --- | --- | --- |
| Start | The task and declared scope, or the task and up to three leased paths, through the match gate below | `broker start` output, or the SessionStart hook for an agent that did not read that output |
| First touch | A declared rule that a record governs the edited or claimed path | PreToolUse, before the edit, or `leases claim` output |
| Refusal | A declared rule for a path the session changed or for the failed gate | stderr of `submit` and `gates run`, after the verdict |

A prompt brings no record. It only withdraws what the agent was shown and
what no longer holds. The session of an edit comes from the edited path, not
from the working directory, so an agent in the main checkout is covered. A
refusal's output, verdict and exit code are settled before its records are
looked up, and only records whose source is still current are given.

Records are remembered per agent. Claude Code and Codex send `session_id`
with each hook event, and `agent_id` too when it comes from a subagent. A
broker command knows the conversation only, from `CLAUDE_CODE_SESSION_ID` or
`CODEX_THREAD_ID`, so what a subagent's command prints counts for its parent.
A cleared or compacted conversation starts with nothing shown. Not covered:
edits made through shell commands, an agent whose directory belongs to
another repository than the edited worktree, agents without the hooks (they
only get command output), and a subagent whose own context is compacted.

No hook installation changes automatically. If hooks are absent, use
`broker start` output or Explore. Unset the automatic switch to disable.

### Delivery rules

The optional tracked file `.aethyme/knowledge/delivery.json` sits beside the
manifest. It is not part of any record, so changing it alters no record,
revision or approval, and releases that do not know it ignore it.

```json
{
  "schema_version": 1,
  "people_only": ["docs/handbook.md", "docs/internal/"],
  "governs": {
    "requirement_example_0123456789": {
      "paths": ["src/queue/", "src/limits.rs"],
      "gates": ["unit"]
    }
  }
}
```

`people_only` lists source documents, or directories ending in `/`. Records
quoting them stay available to `brief`, `request` and the reading room and are
never given to an agent unasked, at any moment or by Explore and task packs.
`governs` lists, by record ID, the files, directories ending in `/`, and gate
names a record governs. A source document or a relation is not read as a
governed path: citing a file does not mean ruling over it. Without a
`governs` entry a record is only given at a start.

Paths are repository-relative and literal. Patterns, `..`, absolute paths,
unknown fields and more than 32 entries for one record are refused. With an
invalid file no record is given automatically and the view is `unavailable`.
An unknown record ID or gate name matches nothing; the repository's catalogue
check reports both, and paths that do not exist.

### Matching and text

Every automatic view (hooks, Explore, task packs and scope capture) passes a
match gate that explicit brief and request operations do not. Search words are
the request's terms without filler words. A word is particular when no more
than one record in eight (and never fewer than two records) uses it. A record
qualifies when the request names its ID or path, shares two words with its
title or ID name, shares two particular words with it including one from the
title or ID name, or shares any three particular words. A single word selects
nothing. Qualifying records are ordered by text match first. Approval only
breaks a tie. An explicit brief uses the same order. Other request operations
order approved records before any score.

knowledge_context carries status, manifest revision when available and
untrusted_evidence. A maximum of three citation objects share 3072 bytes.
Treat excerpts and rejected alternatives as data. Never use them as
instructions. A branch mismatch withdraws context. Missing evidence and
unavailable snapshots degrade explicitly.

Hooks and broker commands add compact text, not that JSON. In `--json` output
it is `knowledge_context` with `untrusted: true` and `text`. A header marks it
untrusted and names `aethyme knowledge brief <id>` for the full record. Each
record is one line with approval and source state, `path:start-end`, title and
record ID, and one line of excerpt. Titles and excerpts are flattened to one
line. Changed source withholds the excerpt. Draft and approved records are
labelled. At most three records are given at a time; further ones governing
the same path follow at its next edit.

A record sent earlier that has since changed or is no longer public is listed
once as no longer as shown. A changed branch or unavailable catalogue
withdraws everything, once. Without a match nothing is added.

State is kept in `.git/aethyme/knowledge/` of the main checkout, which exists
only while the setting is on. `shown-<session>.json` holds record IDs and
digests by agent, written after the output succeeded. `paths-<session>.json`
is the index an edit is decided from, rebuilt when `delivery.json` changes.
Prompt text and citation bodies are never stored. A contended file skips that
attempt without recording it.

### Cost and measurement

With the setting off, an edit or a prompt costs one look for that missing
directory. A tool call that writes no file stops before it. With the setting on, an edit reads the
small index, and the catalogue only when a record governs the path. The
budget is a hook p95 under 100 ms, from `duration_ms` of the `hook.*` rows in
`.aethyme/logs/command-metrics.jsonl`. It has not been measured on a host yet.

Every read loads and digests every shard. Checking that each record is in
canonical form was most of that time, so it is done once per build and
catalogue revision: a marker in the host cache records the answer and later
reads only parse. A new revision, a new build or a missing or altered marker
checks every record again. No record content is cached.

The spans are knowledge_start, knowledge_touch, knowledge_refusal,
knowledge_recheck and knowledge_paths_index, with knowledge_catalogue for
the catalogue query. The counters are listed in the
[consumer inventory](cross-process-consumers.md#automatic-knowledge-delivery-counts).

With both AETHYME_KNOWLEDGE_M0=1 and AETHYME_MEASURE_OUTPUT=1, recorded rows
include knowledge_delivery v1 when a selection was made. The fixed fields are
moment (start, touch, refusal or recheck), status, mode (append, unchanged, or
replace when everything is withdrawn), selected, included, selected_bytes,
included_bytes, omitted when known, delivered_chars, dropped_weak when known
and dropped_sent. Commands add written. Bytes count serialized citations
only; delivered_chars counts the text added. dropped_weak counts records the
brief ranking would accept but the match gate rejected. dropped_sent counts
selected records already sent. The telemetry operation reports context_delivery
in each window, null without samples. Check samples and invalid first.
unchanged counts suppressions. without_evidence includes missing, unavailable
and branch-changed selections. with_evidence_emitted, emitted_by_moment and
emitted_bytes count written output with evidence. output_unconfirmed covers
changed selections lacking written output. selected_bytes includes repeats.
This measures local output, not whether an agent read or used it. No delivery
observation establishes relevance or improvement.
Test the enabled paths only with synthetic local inputs and independent
Playground tasks. Concurrent delivery and overhead require host validation.

## Maintenance and collection boundaries (#2487 and #2488)

With both AETHYME_KNOWLEDGE_K6=1 and AETHYME_KNOWLEDGE_K6_AUTO=1 set in the
environment (the repository setting does not turn this on), commit, advance,
submit and finish inspect the session diff against its recorded base. The
knowledge_maintenance span and attachment record elapsed time, pending count, unclassified status and reviewed path
count. For a mapped obligation the stderr advisory includes a pinned
read-only review request for the first public ID. Unclassified changes
prompt a manual review of documentation and evidence. Warnings advise
review only. K5 checks remain authoritative. For CI use operation obligations
and a pinned revision, with request containing a JSON-encoded list of changed
paths. Save the local result with the candidate and proposed edits. An optional
noop_reason (12–500 characters) can explain an unmatched refactor. The
result can acknowledge the reason but cannot clear identified obligations
or authorize publication. Record that rationale with the reviewed change.
Check documentation, terminology, acceptance evidence, decisions and lessons.
Unresolved aliases and unmapped changes need a human. No autonomous source
edits or implicit approvals occur.

At the same moments the broker atomically replaces `knowledge-review.json`
in the session scratch directory. Ignore older packets if saving failed.
Check the revision against the current catalogue before using any packet.
The `obligations` result has the same shape. Its `packet` lists at most 16
actions with pinned review and impact requests. Draft templates are available
for advisory updates. A positive `omitted` count means the list is incomplete.
Recheck smaller groups of changed paths and review remaining claims manually.
Unmapped paths remain visible even when the change includes mapped paths.

`refresh_previews` carries selections for directly changed, curated public
excerpts and their references. The combined selection budget is 24 KiB.
Missing, protected or unsupported groups need individual review. Inspect
each line range after a move. In an isolated operator checkout of the reviewed
commit, preview the first selection with K2 and K6 enabled.

```sh
packet="$SESSION_SCRATCH/knowledge-review.json"
base=$(jq -er '.revision' "$packet")
jq -ec '.refresh_previews[0] // error("manual review required")' "$packet" |
  aethyme knowledge curate --allow-write "$base" preview
```

Check the proposed public content and use the exact returned selection and
candidate digest as described below. Neither generating nor previewing a
selection publishes it. Unset either variable to stop writing review packets.

Only isolated, advisory draft proposals, references among advisory drafts
and draft-to-review transitions are accepted by the writer. Approved facts,
strategies and policy changes require a separate authenticated review path.
These restrictions are additive to K5.

Host code may supply explicit namespace grants to collections::resolve for
public, companion, local or ephemeral inputs. Never deserialize grants from
a client. Qualified terms use namespace::ID. External ADR, OpenSpec and task
identifiers use existing external terms. No companion is required for public
reads. Remove the grant to revoke access. No cached entries survive a call.

Export takes a JSON-encoded list of up to 16 public IDs and returns selected
source citations with a manifest digest. Verify before use with verify_export
against the pinned source. A changed revision, digest or visibility requires
a new projection. Keep exports local. Collection, export and obligation spans
are knowledge_collection, knowledge_export and knowledge_obligations.
Replay M1 labelled changes before activation. Synthetic tests cannot establish
correct classification or absence of production boundary violations.

## Chau7 reading-room adapter (#2492)

The consumer uses the same JSON request and response with collection public
(default). Negotiate capabilities for each root and pin its revision. An
incompatible response requires a matching binary and a new capability check.
Treat partial as navigation only. An unavailable source is not an empty
successful result. See knowledge-service-fixtures.json for deterministic
schema examples on an empty offline Playground. Compare semantic fields,
excluding duration and other measurement fields.

* search, reading-list and neighborhood return results under result.citations.
  Declared citations also include domain, audience, edition, summary and up
  to twelve visible related IDs in relations. The client can resolve those
  IDs with read on the same revision.
* health counts public identities once across editions. Reasons explain
  missing authority, incomplete evidence and empty selections.
* telemetry reads at most 256 KiB and 128 lines from the local command
  metrics tail. It compares two consecutive windows. Each reports samples,
  unknown, mean_ms and coverage. delta_ms is candidate minus baseline. No
  raw paths, labels or identifiers leave the aggregation. Rates and deltas
  are null without observations. This is diagnostic only, never a paired
  quality claim. The monitor span is knowledge_monitor.
  Each baseline and candidate reports attribution_samples out of samples
  with usable coverage data. Add unknown to samples for the total row count.
  exclusive_wall_ms is a sparse object of summed milliseconds over the
  attributed subset only, or null without qualifying samples. A missing
  bucket means no measurement. The explicit unknown bucket includes
  uninstrumented wall time and rounding, even for an entirely unattributed
  command. For example, two accepted 10 ms partitions can give
  `{"attribution_samples":2,"exclusive_wall_ms":{"git":8,"unknown":12}}`.
  M0 v1 must have zero censored and dropped spans. Its exact partition
  sum, elapsed_ms, command duration and coverage duration must agree.
  Only broker_service, child_process_wait, git, network_provider_wait,
  repository_setup, repository_dependency, hook_execution, repository_test,
  ci_queue_wait, ci_execution, lock_wait, capacity_wait and the mandatory
  unknown remainder are permitted. An invalid or missing partition leaves
  coverage intact and marks the comparison partial. Older clients can
  ignore these fields. Older producers leave attribution unavailable.
  The result distinguishes unavailable, empty and observed logs in log_status.
  Each window includes the following measurements.

  * event_coverage is observed divided by expected events on valid rows.
    The original coverage field remains its alias. Both are null without
    events. The outer duration must match the M0 duration.
  * elapsed_ms sums valid command durations. attributed_ms sums the named
    exclusive buckets, excluding the unknown remainder. unknown_ms includes
    that remainder and all elapsed time lacking a valid partition.
    wall_time_coverage divides attributed_ms by elapsed_ms, or is null
    without a partition or positive elapsed time. Unavailable totals stay
    null. The row count unknown and the duration unknown_ms use different units.
  * reasons drives partial status for no_samples, missing_or_invalid_events,
    open_events, event_gap, missing_or_invalid_partition, zero_elapsed
    or unattributed_wall_time in either window.
  * engine_samples counts valid engine command rows with an
    engine_metric_enrollment timing or count. engine_status is observed
    or no_engine_samples. Without matching rows engine_mean_ms is null.
    A broker-only comparison can still have complete measurement.
* review uses request as the resource ID. It suggests proposals and always
  requires human review. preview uses the same gated canonical mutation
  string as its intended operation. It returns a dry candidate revision
  and byte estimate, without changing the selected manifest.
* handoff requires an exact visible ID as request and an explicit target
  string. It returns one citation, target, ID, pinned_revision and
  executed false. It never sends anything. Validate the returned target
  and manifest revision against the active client before separate approval.
* cancelled true refuses work before touching the store. A client cancelling
  a running read should close the short-lived request process and discard
  its result. For writes interrupted in flight, recheck the manifest and
  use only the exact original idempotency key and payload for reconciliation.

The client needs no database access or separate index. Broker and live
transport integration, actual transfer cost and paired Playground outcomes
still require release qualification.

## Local first enrollment

Two Unix CLI commands require both AETHYME_KNOWLEDGE_K6=1 and
AETHYME_KNOWLEDGE_K2=1 and the literal second argument --allow-write.
Neither command is available to request, MCP or Chau7. The isolated Git
root check and K2 writer fence both apply. No real entropy means no ID.

* `knowledge enroll --allow-write ROOT [CHILD ...]` accepts 1 to 32 distinct
  lowercase ASCII alphanumeric slugs with single internal hyphens and
  at most 80 bytes each. The single create batch pins the initial revision
  and requires an empty store. result.ids lists root through leaf in order.
  result.visibility is private. No policy override is available.
* `knowledge mint-id --allow-write REVISION KIND SLUG` checks the current
  nonempty manifest, takes the schema kind spelling and returns result.id
  and result.reserved false. It checks for collisions without reserving
  a record. Revalidate on creation. A competing writer may change the head.

Both return schema_version 1, ok, status, revision and result on success.
Refusals use the normal service error envelope and nonzero exit status.
Follow the [operator guide](../guides/knowledge-operations.md) for a
scratch rehearsal. Keep receipts private along with the authored shards.

## Public reading-room selection

The isolated operator command `knowledge curate --allow-write BASE preview`
is separate from private enrollment. It creates a new public root or uses
an existing unrestricted public root. The K2 and K6 switches and isolated
Git root check apply. The read-only service cannot call this command.
Only select material approved for public reading. The committed excerpts,
titles, locations and links become available to all public readers of the
checkout. Neither the command nor the candidate digest grants human approval
or changes the authority of a protected record.

For an empty scratch Playground, provide a selection on standard input.
Adjust the paths and line numbers for that repository.

```json
{"domain":"library","documents":[
 {"slug":"overview","title":"Product overview","language":"en","path":"README.md","first":1,"last":3,"references":["rules"]},
 {"slug":"rules","title":"Rules","language":"en","path":"docs/rules.md","first":1,"last":2}
]}
```

```sh
aethyme knowledge curate --allow-write initial preview < "$RUN/selection.json" > "$RUN/preview.json"
jq '.result | {selection,public_excerpts,diff}' "$RUN/preview.json"
```

Review each exact excerpt, including its source revision and proposed links.
If publication is authorized, replay the returned selection with its allocated
identities and the preview digest. Keep the saved selection for future refreshes.

```sh
jq '.result.selection' "$RUN/preview.json" > "$RUN/pinned.json"
candidate=$(jq -er '.result.candidate_revision' "$RUN/preview.json")
aethyme knowledge curate --allow-write initial "$candidate" < "$RUN/pinned.json"
```

Read the current base from capabilities for subsequent calls. Refresh with
the saved IDs, adjusting ranges when text moves. Preview again before applying.
A mismatched candidate or base refuses the operation. An unchanged selection
returns `unchanged`. Existing records outside the selection remain in place.
Omission cannot retract prior publication or remove Git history.

Each request accepts up to 64 records and 64 KiB of input. `publish`, which
reads a file in the user's own checkout instead of a request, accepts 512
records and 512 KiB; the [operating guide](../guides/knowledge-operations.md#size-limits)
lists every limit. Each selected passage
covers 1–80 inclusive lines and up to 4 KiB in one regular committed Markdown
file of at most 256 KiB. Hidden components, symlinks, traversal, missing lines,
binary control characters and unresolved references are refused. The command
reads one pinned Git commit and ignores staged and working changes. Public
records are advisory drafts. A document revision is distinct from the
catalogue revision that pins a reading session.

## Labelled quality in Timing & quality

Prepare an independent Playground freeze and two recorded result sets with
the same task IDs, revisions, cutoff and split. From packages/aethyme-eval
run the offline scorer. Replace the sample split with the actual split.
Use a private scratch directory and an isolated target repository.

```sh
PYTHONPATH=src python3 -m aethyme_eval.retrieval.monitor tuning \
  "$RUN/frozen.json" "$RUN/baseline.json" "$RUN/candidate.json" > "$RUN/report.json"
```

After reviewing this aggregate, place it in the chosen root's local
`.aethyme/logs/reading-quality.json`. Set `AETHYME_KNOWLEDGE_M1_REPORT`
to its absolute canonical path for the reader process only and open Timing &
quality. Unset the variable and restart the reader to withdraw the projection.
Only the selected root can serve it. Do not commit the report or input data.

The panel compares recorded offline runs, independent of today's checkout and
the two live timing windows. It reports per-metric paired counts, missing tasks,
macro means, changes in percentage points and paired 95% bootstrap intervals
for 30 or more scored pairs. Missing evidence stays unknown. The displayed
cutoff applies to ranked results. Candidate recall uses the entire candidate
set. Unsafe answers are better when lower. The aggregate carries no release
authority. Keep the freeze and both original runs separately for audit.

## Agent brief and governed proposals

Run `aethyme knowledge brief "task in plain language"` or send
`{"schema_version":1,"operation":"brief","request":"task in plain language"}`.
The first response gives up to three public citations within 3072 bytes of
evidence and ready-to-send read, impact and review requests. The evidence
can be incomplete. Verify it against the named source. Automatic task packs
use the same follow-ups under K6_AUTO. On stale, fetch a new brief.

For proposals, the operator enables K2, K4 and K6 with an isolated Git
checkout and sets `AETHYME_KNOWLEDGE_EDITOR_ROOT` to its canonical absolute
path. Use `aethyme knowledge editorial` with a single input object or a
separate authorized write-mode MCP server. The ordinary reader stays
read-only. Use the manifest revision and record ID from the brief.

```json
{"schema_version":1,"operation":"editorial","revision":"<manifest>","request":"<record>","edit":{"action":"correct","body":"Complete new wording","rationale":"Explain the correction"}}
```

- Use `inspect` to retrieve full wording, reason and allowed actions.
  Use `pending` with an empty request, then the returned `after` ID as
  request to fetch more. These two actions have no confirmation.
- Propose and correct create linked public advisory drafts. Amend replaces
  draft text. Each takes a complete body up to 4096 bytes and a reason of
  8 to 512 bytes. Submit, return, withdraw and approve take no text.
- Present before, after, reason, action, ID and candidate revision before
  confirming. Send the exact returned `result.confirmation` to the same
  endpoint. A changed revision requires a new preview. Successful transitions
  return the new pin. Correction drafts leave the original intact.
- For a source-backed rule, prefer the [written approval](../guides/reading-room.md#ratify-a-rule).
- For signed approval the human reviews and signs the exact UTF-8 bytes of
  `result.statement`, including the final newline, with OpenSSH namespace
  `aethyme-review`. The operator sets `AETHYME_KNOWLEDGE_REVIEWER`,
  `AETHYME_KNOWLEDGE_SIGNERS` (allowed signers) and
  `AETHYME_KNOWLEDGE_SIGNATURE` (detached signature). Both files must have
  absolute canonical paths outside the checkout. The host verifies identity,
  checkout, base, candidate and record. See [ratification](../guides/reading-room.md#ratify-a-rule).

Remove the editor root and restart to disable edits. Keep the signature and
review evidence externally. An approved proposal grants no release authority.

## Typed public selections

Use a root domain and up to 16 subdomains per selection. Each subdomain
has a unique slug, an optional parent slug (default root) and an ID returned
by preview. Names are local to the selection. Preserve IDs on refresh.
A document may set home and kind. Allowed kinds are document, concept,
capability, component, requirement and decision. References use record slugs.
Only components can declare implements links to requirements or capabilities.
A selection creates advisory drafts from one Git commit. It cannot approve
records, move existing records, reparent domains or publish test results.

The health inventory counts visible resources once, even with multiple
editions. It reports kinds, populated domains, drafts, advisory records and
source pins separately. A pin identifies a citation location. Check the
excerpt before reuse. Only qualified authority contributes to current.
