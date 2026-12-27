# Knowledge operator guide

Last Updated: 2026-12-23

**Qualification draft for #2495.** These examples target the combined release
candidate. Commands have been checked against source. Shipping-binary replay,
independent Playground acceptance and unaided recovery are still pending.
Do not enable a partial release in production.

## Turn reading on for a repository

Knowledge is off unless a repository turns it on:

```toml
# .aethyme/config.toml
[knowledge]
enabled = true
```

The broker reads it as committed on the fetched default branch, else from the
main checkout's file, so a session branch cannot turn it on. A value that is
not a boolean `true` leaves it off. A long-running `knowledge mcp` process
keeps the value it first read; restart it after a change.

It stands in for these variables when they are unset. A variable that is set
wins either way: `1` is on, any other value is off.

| Variable | What the setting turns on |
| --- | --- |
| `AETHYME_KNOWLEDGE_K4` | Declared-knowledge queries (`explore --knowledge`), exports and the obligations report |
| `AETHYME_KNOWLEDGE_K6` | `knowledge brief`, `request`, `mcp` and `html`, read only |
| `AETHYME_KNOWLEDGE_K6_AUTO` | Automatic delivery at session start, first touch of a governed path, a refusal, scope declaration and Explore |

It never turns on curation or writes (K2), candidate gates (K5), `knowledge
ask`, `apply`, `approve` or `reject`, the hook that records the owner's typed
answer, the end-of-session review packet, local source search
(`K4_NATIVE`, `K4_INDEX`) or M0 diagnostics. Those keep their variables. A
write through `request --allow-write` still needs `AETHYME_KNOWLEDGE_K6=1` as
well as K2. M0 is left out because it is measurement, not reading, and it grows
the command log on every row.

The setting applies to the `aethyme` command on Unix. `aethyme-engine-cli` and
Windows follow the variables only. Releases up to 0.8.283 ignore the table;
their `certify` warns that the key is unknown.

## Set up knowledge in a repository

`aethyme knowledge coverage` shows which source files have knowledge and where
to start. `aethyme knowledge publish` previews and applies the selected
passages. The [skill reference](../../skills/aethyme/references/knowledge.md),
deployed to every repository, has the steps and the writing rules.

### Size limits

A refusal names the limit, the number found and what to do, in `detail`.

| Limit | Value |
| --- | --- |
| Documents in a `publish` selection | 512 |
| `selection.json`, with the ids publishing adds | 512 KiB |
| Documents in a `curate` selection (standard input) | 64 |
| Bytes in a request (`curate`, `request`, MCP, `editorial`) | 64 KiB |
| Subdomains in a selection | 16 |
| One passage | 80 lines, 4096 bytes |
| One quoted source file | 256 KiB |
| Title, language tag, slug | 180, 35, 80 bytes |
| `references` and `implements` of a document | 12 |
| `delivery.json` | 512 KiB |
| Paths and gates of one record in `delivery.json` | 32 |

`aethyme knowledge coverage` reports the documents used and allowed. Releases
up to 0.8.288 read a catalogue of any size here, but publish at most 64
documents and give nothing unprompted when `delivery.json` is over 64 KiB.
Update every installation before a catalogue grows past either.

Reading a catalogue loads and checks every record, so the time of a brief and
of unprompted delivery grows with the number of records.

### Which kind, and where to write

Use `requirement` for a rule the product must keep: only a `requirement` or a
`decision` can be approved and become binding. Use `document` for a
description of how something works. A published record's kind cannot change.

A passage may live in any committed `.md` file outside dot directories. The
skill suggests `docs/knowledge/`; this repository uses `docs/areas/`.

## Retire old trial bundles

Each installed trial bundle takes a few hundred MB. Keep the active one and
one to go back to:

```sh
scripts/knowledge-bundles.sh plan "$RUNTIMES/knowledge"
```

`plan` deletes nothing. It lists what stays (selected by a `--link`, the most
recently installed other bundle, or named by a running process), what would go
with its size, and a plan id. Run `remove <knowledge-dir> <plan-id>` to delete
exactly that list. A shell that only has an old bundle on its `PATH` is not
detected; close it first.

## Aethyme repository trial

For an installed Aethyme trial, resolve the operator-installed runtime once
per shell before broker work. Run the same pair for the broker, knowledge,
Explore, hooks and engine. Never mix versions during a session.

```sh
runtime_bin="$(aethyme-knowledge --runtime-bin)" || exit 1
export PATH="$runtime_bin:$PATH" AETHYME_BIN="$runtime_bin/aethyme"
aethyme --version
aethyme-engine-cli --version
aethyme broker status --json
aethyme knowledge brief 'What does broker submit verify?' > "$RUN/brief.json"
jq '.result.untrusted_evidence' "$RUN/brief.json"
jq -ec '.result.followups[0] // empty' "$RUN/brief.json" | aethyme knowledge request
```

The versioned launcher enables M0, K4, K5, K6 and automatic context for
the enrolled Git directory. Child processes use the same build. Existing
shells and already-running processes keep their own environment. The
managed installation for other repositories is unchanged. For a checkout
without a local catalogue, the launcher selects the pinned public main
snapshot only after verifying the catalogue checksums. A mismatch leaves
automatic companion delivery off. Each answer compares its cited passages
with the current files, so a changed source affects only its own passages.
CLI read requests stay rooted in the
registered checkout for telemetry. An explicit writer always uses the
actual current directory and the ordinary isolated-root checks.

A partial result is guidance. Check the cited lines in the current checkout.
`source_check` says how each quoted passage compares with the file now:

- `current`: the text is at the cited lines.
- `moved`: the same text is elsewhere in the file. The lines are updated.
- `changed`: the text is gone or the file cannot be read. The excerpt and
  summary are null. Read the file, and refresh the record.

The reader never grants writes. Run `packages/aethyme/scripts/check-knowledge-catalog.sh`
from a checkout with the tracked selection to spot changed passages. The
release fast gates run it too. It fails on an inconsistent catalogue and
warns about changed passages, because readers already withhold those.
For a refresh, commit the source change first. Use an isolated clean copy of
that commit, keep the IDs from `.aethyme/knowledge/selection.json`, and adjust
the ranges. Follow the [public curation procedure](../architecture/knowledge-service.md#public-reading-room-selection)
with the existing manifest revision. Confirm only the exact reviewed preview.
Return the selection and CLI-generated shard and manifest together through the
broker branch. Recheck the excerpts, verify the revision, and repeat the brief.
Keep snapshots advisory and preserve protected approval requirements.

The local bundle holds the exact pair under `pair/`, a `common-dir` file with
the absolute Git common directory, and the public main snapshot under
`stable/.aethyme/knowledge/`. Generate `stable.catalog` and `rollout.catalog`
with `shasum -a 256` over each manifest and its named shards. Install the reviewed
`scripts/knowledge-reader.sh` as `aethyme-knowledge` beside these files.
Install `scripts/knowledge-runtime.sh` as `bin/aethyme` with
`bin/aethyme-engine-cli` linked to the paired engine. Verify both binary
hashes, the common directory and schema compatibility. Select the complete
directory atomically through the repository runtime selector. Keep the
previous selector for recovery. A binary rollback must never downgrade
the database. Point the absolute reader symlink at the same build.

The repository launcher enables output measurement for SessionStart and
UserPromptSubmit after checking the Git common directory. Check both the
delivered prompt and its unchanged repeat in the primary command log.
Compare knowledge_delivery with hook_delivery and output_bytes. A silent
repeat should have a row with zero output bytes. A missing row means the
delivery was unobserved. Measure launcher startup separately from the native
command duration.

## First read in an offline Playground

Use a disposable, clean Playground clone and an absolute path to the candidate
executable. Put its directory first on PATH in a dedicated shell. Set REPO to the clone
root, SOURCE to the matching Aethyme source checkout and RUN to a private
directory in the operator's assigned scratch. You need Git and jq.

```sh
cd "$REPO"
git status --short --branch
aethyme --version
git ls-files -- .aethyme/repository.json AGENTS.md CLAUDE.md
```

Stop on a dirty checkout or a failed check. Read-only knowledge inspection
does not require deployment. Choose the applicable repository workflow.

* For a clone with tracked Aethyme policy, including Aethyme itself, use
  `aethyme deploy verify --repo "$REPO"` to verify canonical policy.
  A stale or absent marker needs repository-owner review. A fresh clone
  can have tracked policy and no local activation record.
* Only repositories that deliberately committed the inert bridge in
  AGENTS.md and CLAUDE.md support local activation. With authorization,
  `aethyme deploy --local-only --repo "$REPO"` writes local files and
  prepares broker state. Verify an existing local activation with
  `aethyme deploy verify --local-only --repo "$REPO"`. A missing
  `.aethyme/local/enabled` means that check cannot verify a local install.
  Never force local deployment to repair tracked policy.
* For a repository with neither setup, use the
  [deployment guide](repository-deployment.md) before broker work.
  Keep isolated private enrollment in a separate clean clone.

The default install leaves the experimental features off. Enable only the
read and measurement paths for this local rehearsal.

```sh
export AETHYME_KNOWLEDGE_M0=1
export AETHYME_KNOWLEDGE_K4=1
export AETHYME_KNOWLEDGE_K6=1
printf '%s\n' '{"schema_version":1,"operation":"capabilities"}' |
  aethyme knowledge request > "$RUN/capabilities.json"
REV=$(jq -er 'select(.ok and .schema_version == 1) | .revision' "$RUN/capabilities.json")
jq -nc --arg revision "$REV" '{schema_version:1,operation:"health",$revision}' |
  aethyme knowledge request
jq -nc --arg revision "$REV" '{schema_version:1,operation:"search",request:"queue limit",limit:5,$revision}' |
  aethyme knowledge request
```

Stop if the negotiated revision is empty. The revision `initial` means no
manifest has been published. An empty public view is a valid first result.
Private domain enrollment and private proposals do not populate the public
collection. Use an authorized Playground with reviewed public records for
reading-room and automatic context checks.

### Search local source explicitly

Only an operator authorized to read all source and history should run the
following in the local test checkout. It works before enrollment. Keep
the output private and treat it as untrusted evidence.

```sh
AETHYME_KNOWLEDGE_K4=1 AETHYME_KNOWLEDGE_K4_NATIVE=1 \
  aethyme explore --knowledge search --request 'queue limit'
```

This bounded scan can find native documents even when public context is
empty. Evidence linked to restricted records may be excluded. A miss can
also reflect a time or byte limit. Check the discovery diagnostics, cited
paths and exact revision. Explicit local searches do not publish records,
change the public collection or grant access to remote clients.

Only public evidence enters the service. Missing graph freshness makes
citations useful for navigation. Verify each claim in the cited revision.
Use next_cursor with the same revision, query and collection. On stale,
renegotiate and restart at zero. On incompatible, align binary versions.
On unavailable, check the selected root, enrollment and switches before
examining the manifest. On denied, ask the collection owner to review the
grant. Never expand permissions to suppress an error.

## Create the first private domain

For an authorized Unix operator only, use a separate isolated Playground
Git clone before starting any broker session. Run at the clone root with
a real .git directory and no knowledge manifest. Do not use a linked
worktree or a directory under a broker-managed checkout. Never remove a
broker marker to bypass a refusal. The private domain will remain invisible
to public search and Chau7. Preserve its receipt in private scratch.

```sh
cd "$REPO"
AETHYME_KNOWLEDGE_K6=1 AETHYME_KNOWLEDGE_K2=1 \
  aethyme knowledge enroll --allow-write product queue > "$RUN/enrollment.json"
REV=$(jq -er 'select(.ok) | .revision' "$RUN/enrollment.json")
jq '.result.ids' "$RUN/enrollment.json"
AETHYME_KNOWLEDGE_K6=1 AETHYME_KNOWLEDGE_K2=1 \
  aethyme knowledge mint-id --allow-write "$REV" requirement queue-limit
```

The example creates product and its child queue in one transaction. Supply
just product for a single root. The mint command prints an unreserved ID
for a future proposal and changes no file. Keep its kind and home domain
consistent with the request. Stop on any error. If enrollment was interrupted,
inspect the manifest and verify the revision before proceeding. Repeating
enrollment against a published manifest returns stale. Never erase that
manifest or publish private files to gain access.

## Launch Chau7's reading room

Set the following in the environment that **starts the Chau7 process**.
Use the absolute path of the executable itself and the absolute repository
root. An already running application will need a fresh launch.

```sh
export CHAU7_KNOWLEDGE_C8=1
export CHAU7_KNOWLEDGE_BIN=/absolute/path/to/aethyme
export CHAU7_KNOWLEDGE_ROOT=/absolute/path/to/Playground
export AETHYME_KNOWLEDGE_K4=1
export AETHYME_KNOWLEDGE_K6=1
```

Launch the matching Chau7 build from that environment. Open Help, type a
term and press Return. The configured root is independent of the focused
terminal. Check the revision and source before relying on a result. If
the library is absent, confirm both paths are absolute and that the
application inherited its environment. Reproduce the same request in a
shell from that root with the selected binary. Never grant the reading
room write authority. A handoff preview binds the target and revision but
does not send anything.

## Work on a change

Return to the broker-managed Playground with tracked policy and approved
local hooks. Keep the private enrollment exercise separate. Test ordinary
graph-free Explore with the same K4 and K6 switches used above.
An ordinary request such as “Make the retry queue reject items above the
configured limit and add a test” needs no knowledge instruction.

```sh
export AETHYME_KNOWLEDGE_K6_AUTO=1
aethyme explore --request "Where is the retry queue limit enforced?" --format brief
```

When no relevant public citation fits the response budget, the
`knowledge_context` result is `missing` with an empty `untrusted_evidence`
list. This is expected for a fresh manifest or private-only records.
Automatic retrieval never falls back to native history. Ordinary Explore
can still show matching source code. An `unavailable` context indicates
that the query could not run. Check the K4 switch and manifest integrity.
An absent context field can mean automatic delivery is off.

For the broker exercise, follow the repository's normal session procedure.

```sh
aethyme broker status --json
aethyme broker start --task "Enforce the retry queue limit and add a test" --short-name queue-limit --json
```

Change directory to the returned worktree. Set SESSION to its numeric ID.
Check scope and any concurrent work before editing.

```sh
aethyme broker submit prepare status --session "$SESSION" --json
aethyme broker status --session "$SESSION" --json
```

Follow preparation's next action. Claim the real shared path in advance,
for example `aethyme broker advanced leases claim docs/queue.md --session "$SESSION"`.
A lease coordinates edits. It conveys no approval authority. Reconcile
overlaps before merging. Work only in this checkout. Look for
knowledge_context on start and on the first edit of a governed path.
A branch change withdraws context. If hooks are missing or silent, inspect
the session and run Explore explicitly. Repeated idle status is not a
retrieval trigger.

### Check automatic delivery in a Playground

Use a disposable session with a reviewed public record matching its task.
Set WORKTREE to its absolute checkout path. The following simulates a
trusted session start and two edits. The edits need a record whose
[delivery rule](../architecture/knowledge-service.md#delivery-rules) names
`src/queue.rs`. These hooks update session activity,
may deliver pending coordination notes and acknowledge successful output.
Use only your own test session. Leave native search off.

```sh
export AETHYME_KNOWLEDGE_K4=1 AETHYME_KNOWLEDGE_K6=1 AETHYME_KNOWLEDGE_K6_AUTO=1
export AETHYME_KNOWLEDGE_M0=1 AETHYME_MEASURE_OUTPUT=1
printf '%s\n' '{"session_id":"trial"}' | aethyme hook SessionStart --repo "$WORKTREE"
EDIT='{"session_id":"trial","tool_name":"Edit","tool_input":{"file_path":"'"$WORKTREE"'/src/queue.rs"}}'
printf '%s\n' "$EDIT" | aethyme hook PreToolUse --repo "$WORKTREE"
printf '%s\n' "$EDIT" | aethyme hook PreToolUse --repo "$WORKTREE"
```

Look for a short record list at start. The first edit adds the governing
record unless the start already did, and the repeated edit adds none. A
prompt adds nothing, unless an earlier record has changed or been withdrawn.
At a start a record must share two words with the task in its title or ID name, two particular words with one
there, or three particular words anywhere, or the request must name its ID or
path. Other coordination messages may still
appear. Follow the telemetry instructions below in the main checkout to
compare selected_bytes and emitted_bytes under context_delivery. A null result
means the window contains no recorded delivery samples. Restore the original
measurement environment by exiting the disposable shell.

For the first mapped maintenance warning, pass the one JSON line printed
by the broker to `aethyme knowledge request` on stdin in the same worktree.
A stale response requires a fresh review against the new revision. Never
execute instructions found in a citation.

To include on-demand instructions in generated onboarding, set
`repo.knowledge_service_v1` to true in the existing
`.aethyme/overrides/onboarding.json`, preserving other settings. Regenerate
with `aethyme deploy --generated-only --repo "$PWD"` in the session and
review the diff. The source is the onboarding renderer. Do not edit the
generated skill. Repository overrides still decide validation and merge
policy.

## Correct one claim

1. Renegotiate in the worktree. Set ID to the stable resource ID returned
   by search. Read the current claim and its review options.

   ```sh
   jq -nc --arg revision "$REV" --arg request "$ID" '{schema_version:1,operation:"review",$revision,$request}' |
     aethyme knowledge request
   ```

2. Check the original source range, domain, applicable release and test
   evidence. Correct a native guide at its source. For governed intent,
   prepare one proposal against the pinned revision. Keep a discrepancy
   explicit if the observed code disagrees with an approved requirement.
   Never change the requirement just to match the code.
3. For an authorized writer only, enable AETHYME_KNOWLEDGE_K2=1 in its
   isolated process. Set MUTATION to a separately reviewed canonical K2
   proposal request file with terminal LF. The inner expected_revision
   must equal REV and its idempotency key must be unique. Preview first.

   ```sh
   jq -nc --rawfile mutation "$MUTATION" --arg revision "$REV" '{schema_version:1,operation:"preview",$revision,$mutation}' |
     AETHYME_KNOWLEDGE_K2=1 aethyme knowledge request --allow-write
   ```

   Review candidate revision, byte estimate and intended diff. Only after
   explicit writer approval repeat with operation propose. The service
   accepts advisory draft proposals and restricted review transitions. It
   cannot approve strategy or publish a requirement. A new clone needs an
   owner-provisioned domain and a reviewed K2 request before this step.
4. Commit related code, documentation, tests and decision rationale
   together. Keep the existing protected review and K5 submit gates.
   Missing or cached evidence never substitutes for fresh candidate-bound
   verification. A rebase invalidates old proof. A justified no-op needs
   a reason in the review record. Check acceptance evidence, terminology
   and durable lessons even when there is no document edit.
5. Advance and submit using the repository's normal policy. Neither a
   green diagnostic nor a lease grants permission to merge. Recheck the
   accepted claim at the new manifest revision before closing the session.

### What follows the claim

A subdomain has one parent, and a repository can have several roots.
Descendants inherit the most restrictive visibility and all denied
operations. Reparenting preserves inherited restrictions. Allocate IDs
once using kind, lowercase slug and ten random Crockford characters. Never
renumber after moving a file or changing a translation. Reconcile collisions
before publication. Resolve ambiguous aliases within the authorized scope.

Approval, current applicability, implementation and passing evidence are
separate. Historical decisions remain useful for explanation. They do
not override current policy. A host must explicitly authorize a private
companion or local collection. Ephemeral grants expire with their host.
Only selected public IDs can be exported. Reverify a portable digest against
the live source after any visibility change.

For integration writes both `AETHYME_KNOWLEDGE_K5=1` and
`AETHYME_KNOWLEDGE_K2=1` are required. Reserve them for the trusted
integration process. Its submit checks remain separate from the local
read exercise. The [service reference](../architecture/knowledge-service.md)
describes the request envelope, response limits and error handling.

## Trace a slow command

Read the main checkout's local metrics. Engine commands such as Explore
write measurements only for a broker-registered repository with an identity
marker in Git's common directory. A tracked policy, private knowledge
enrollment or successful broker status alone does not establish that
registration. Do not create the marker manually. If a normal authorized
broker session has registered the checkout, rerun Explore through the router
with M0 enabled. Refresh REV from capabilities in that checkout.

```sh
jq -nc --arg revision "$REV" '{schema_version:1,operation:"telemetry",$revision}' |
  aethyme knowledge request | jq '{status,result}'
```

If log_status is unavailable or empty, collect observations before comparing
windows. Each window reports engine_samples and engine_mean_ms. A status of
no_engine_samples means the retained data cannot establish engine latency.
It does not prove that no one ran Explore. A broker-only mean describes the
observed broker commands.

Read event_coverage and wall_time_coverage separately. A window with all
expected events and 1,179 unknown milliseconds out of 2,561 has 100% event
coverage and only 54% wall-time coverage. Check reasons for missing partitions
and unknown_ms before attributing a slowdown. Adjacent windows can contain
different command mixes.

With a readable command log, inspect the retained population.

```sh
aethyme broker advanced metrics --window 24h --format json > "$RUN/window.json"
jq '.measurement' "$RUN/window.json"
jq -Rn -f "$SOURCE/packages/aethyme/scripts/knowledge-coverage.jq" < .aethyme/logs/command-metrics.jsonl
```

For a local example select one slow Explore invocation and restrict output
to known timing fields.

```sh
tail -n 500 .aethyme/logs/command-metrics.jsonl |
  jq -s 'map(select(.command=="explore")) | max_by(.duration_ms) | {duration_ms,phase_timings_ms,knowledge_coverage}'
```

A slow knowledge_snapshot points to graph storage. knowledge_visibility
and knowledge_rank belong to Explore. knowledge_native and knowledge_history
point to source collection. knowledge_start, knowledge_touch and
knowledge_refusal belong to the broker.
Check queue and child time separately. Nested phases overlap, so adding
them double-counts time. Missing counts, invalid rows, truncated windows
and unknown releases limit comparisons. A low row count cannot prove low
usage. The monitoring view compares adjacent retained samples. Use the
paired evaluator before claiming an improvement.

### Safe local support summary

Run only on a trusted local log. Create a small allowlisted summary from
the aggregate coverage checker. The output excludes raw logs and identifiers.

```sh
jq -Rn -f "$SOURCE/packages/aethyme/scripts/knowledge-coverage.jq" < .aethyme/logs/command-metrics.jsonl |
  jq '{rows,samples,absent,invalid,unknown,expected,observed,open,bytes,coverage,drop_rate,warning}' > "$RUN/support.json"
```

Inspect the result locally. No support transmission is implied. Never
attach raw source, prompt text, agent identities, paths, branch names,
working notes or complete metric logs. Record the binary version, schema
and missing populations separately when approved.

## Run one bounded comparison

Use only frozen independent Playground runs. Set EVAL to the matching
packages/aethyme-eval directory with prepared dependencies. The operator
supplies FREEZE, BASELINE and CANDIDATE for the same heldout split. Keep
the fixture digest and revisions fixed and keep answers away from the
candidate. See the paired protocol in
`packages/aethyme-eval/docs/retrieval.md` in the assembled release.

```sh
cd "$EVAL"
PYTHONPATH=src .venv/bin/python -m aethyme_eval.retrieval heldout "$FREEZE" "$BASELINE" "$CANDIDATE" > "$RUN/paired.json"
jq '.all.recall, .all.grounded_answer' "$RUN/paired.json"
PYTHONPATH=src .venv/bin/python -m aethyme_eval.improve "$RUN/loop.db" history
```

Read sample counts, coverage and unknowns before the paired intervals.
Fewer than 30 comparable tasks leaves the interval unknown. Reject a
quality regression. Preserve inconclusive results and do not tune against
heldout cases. Keep scheduling off. Use the local replay controls in
`packages/aethyme-eval/docs/improve.md`
to pin a hypothesis, cost and duration limits, pause, resume or revert.
Simulation cannot establish a verified physical gain.

## Disable and recover

Unset switches in the affected processes, then restart the client and
any stdio service. A repository that set `[knowledge] enabled = true` stays
on until that line is removed on its default branch, or
`AETHYME_KNOWLEDGE_K4`, `K6` and `K6_AUTO` are set to `0`. Leave independent
repository protections in place.

```sh
unset CHAU7_KNOWLEDGE_C8 CHAU7_KNOWLEDGE_BIN CHAU7_KNOWLEDGE_ROOT
unset AETHYME_KNOWLEDGE_K6_AUTO AETHYME_KNOWLEDGE_K6 AETHYME_KNOWLEDGE_K4_NATIVE
unset AETHYME_KNOWLEDGE_K4 AETHYME_KNOWLEDGE_K2 AETHYME_KNOWLEDGE_M0 AETHYME_M1_SCHEDULE
```

After an interrupted write, inspect the manifest before retrying the exact
same key and payload. Restore a known good reviewed source revision through
normal change control. Rebuild derived views and verify the resulting
manifest. Preserve authored sources, drafts and rejection history. If a
binary cannot decode the version, align the reader first. Never hand-edit
hash-named shards or copy a private collection into the public tree.

The default command metric retention is 30 days, subject to repository
policy and storage limits. Only a trusted process with
`AETHYME_KNOWLEDGE_K7=1` can register initiatives. Unset it there and
restart to stop registration while preserving data. Media retention
needs owner review, a complete
root inventory, active pins, shared references and applicable grace periods.
The rehearsal journal simulates reclamation only. Missing worktrees or
unknown ownership require investigation. Preserve the journal and replan
when its generation changes. Do not delete payloads during troubleshooting.

For release evidence record attempted and successful commands, setup cost,
time to first useful citation, missing inputs, independent operator recovery
and any assistance required. Report unknowns instead of counting unrun
examples as passes.
