# Review Routing

Last Updated: 2026-10-07

Which reviews a change needs, who performs them, and what the pull request
says about it. Three independent tables in `.aethyme/config.toml`:

| Table | Question it answers |
| --- | --- |
| `[review.trigger]` | Does this change need a review, and should one be spent now? |
| `[review.routing]` | Who performs it -- a Chau7 agent, a provider bot, or nobody? |
| `[review.projection]` | What does the pull request show about it? |

Each is read independently. Enabling one does not enable the others, and a
repository may sensibly run projection with no routing (record the decision,
let CI carry the check) or routing with no projection (review quietly).

## Review automation is off by default

The three review action tables are off by default, at three separate levels:

- A repository with no `.aethyme/config.toml` loads the default policy.
- A `.aethyme/config.toml` with no `[review.*]` table loads the default policy.
- A `[review.*]` table without `enabled = true` is the default policy.

With the default action policy, `eligible_types` returns nothing, so nothing is
scheduled, nothing is routed, and nothing is projected. No comment appears, no
label is written, and no agent starts. Size classification and its default
warning remain independent: `review plan` reports the tier, and `broker push
--pr` warns above 14 changed files or 999 changed lines. These diagnostics do
not schedule reviews or write to the pull request.

Confirm it for any repository without changing anything:

```console
$ aethyme broker advanced review plan --base aethyme/integration --pr 42
{
  "assumptions": [
    "no reviews have been spent on this pull request yet",
    "no Chau7 tabs and no reviews are in flight",
    "the pull request carries no labels and no Aethyme comment"
  ],
  "base": "aethyme/integration",
  "change_root": "/path/to/your/worktree",
  "changed_paths": 25,
  "classification": { "areas": [], "requested": [], "risk": null, "surfaces": [] },
  "decisions": [],
  "dispatch": [],
  "eligible": [],
  "head": "004a802b77b79c2d32d063e831374dc2b752fbbd",
  "performed": false,
  "policy_root": "/path/to/the/repository",
  "projection": [],
  "projection_enabled": false,
  "pull_request": 42,
  "routing_enabled": false,
  "trigger_enabled": false
}
```

`performed: false` is not a property of the dry run alone. **Nothing in this
feature performs anything yet.** What ships is the decision plane: pure
functions from a change to a list of actions, and one command that prints
them. The executor that would take a `spawn_chau7_review` action and start an
agent, or hand an `add_labels` action to `aethyme broker advanced gh`, is not wired up.
An operator can therefore write and tune a policy against real changes, read
exactly what it would do, and run the resulting `gh` commands by hand, with no
risk that a half-written rule acts on a live pull request.

## A complete configuration

Append to `.aethyme/config.toml` at the repository root. Every value below is
explicit, including the ones that match the default, so the file reads as a
decision rather than an omission.

```toml
# ---------------------------------------------------------------------------
# Which reviews a change needs.
# ---------------------------------------------------------------------------
[review.trigger]
enabled = true
# Fork pull requests are not reviewed unless this is true. See "Fork pull
# requests" below before turning it on.
include_forks = false

# A rule fires when EVERY condition it names holds. A rule that names no
# condition matches every change -- which is how you say "always".
[[review.trigger.rule]]
name = "always-code-review"
require = ["code"]

# Paths are repository-relative, as `git diff --name-only` prints them.
# `*` matches one segment, `**` matches any number of segments including zero.
[[review.trigger.rule]]
name = "security-sensitive-paths"
require = ["security"]
paths = [
  "packages/aethyme/rust/crates/aethyme-broker/src/operations.rs",
  "packages/aethyme/rust/crates/aethyme-broker/src/ship.rs",
  ".github/workflows/**",
]

# Conditions may also read what the author declared, and who the author is.
# `from_fork = true` only ever matches with `include_forks = true` above.
[[review.trigger.rule]]
name = "untrusted-input"
require = ["security"]
from_fork = true

[[review.trigger.rule]]
name = "first-change-from-a-new-contributor"
require = ["code", "conventions"]
first_time_contributor = true

[[review.trigger.rule]]
name = "the-author-said-this-is-risky"
require = ["security", "performance"]
min_risk = "high"

[[review.trigger.rule]]
name = "schema-changes-on-a-retarget"
require = ["data"]
on = ["base_retargeted", "replacement_commit"]
areas = ["database"]

# A model reviewing its own output has correlated blind spots exactly where
# review is supposed to be independent.
[[review.trigger.rule]]
name = "independent-eyes-on-model-authored-work"
require = ["code"]
models = ["claude-opus-5"]

# How often a dimension may be spent. Rules decide what a change deserves;
# this decides what it gets, and is what keeps a rich rule set from becoming a
# quota bonfire on a branch with forty pushes.
[review.trigger.default_schedule]
debounce_seconds = 600       # absorb a burst of pushes
max_per_pull_request = 8     # 0 = no cap
always_on_new_head = false   # re-review on a new head even past the cap

[review.trigger.schedule.security]
debounce_seconds = 0         # never delay a security review
max_per_pull_request = 0     # and never cap one
freshness = "head"           # the default: valid until the head SHA changes

[review.trigger.schedule.code]
# A moving base changes what this diff means, so invalidate on it too.
# Opt-in, and it costs a re-review of every open pull request per merge
# into the base branch.
freshness = "head_and_base"

# ---------------------------------------------------------------------------
# Who performs a review.
# ---------------------------------------------------------------------------
[review.routing]
enabled = true
workspace_root = ".aethyme/reviews"   # relative paths resolve against the repo root

# A dimension with no route of its own gets this one.
[review.routing.default_route]
backend = "record"

[review.routing.route.security]
backend = "chau7"
max_concurrent = 1            # 0 = unbounded
stale_after_minutes = 360     # give up on an unfinished review after 6h; 0 = never
instructions = "Pay attention to the broker's coordinated-write path."

[review.routing.route.code]
backend = "provider_comment"
mention = "codex"             # stored without the `@`

# Where this dimension goes when the provider refuses, keyed by why.
# Omit it and a refusal changes nothing -- which is what every repository
# that does not write this table gets.
[review.routing.route.code.on_refusal.quota_exhausted]
backend = "chau7"
max_concurrent = 1            # the fallback's own budget, not the route's

# ---------------------------------------------------------------------------
# What the pull request shows.
# ---------------------------------------------------------------------------
[review.projection]
enabled = true
comment = true                # one comment Aethyme owns and edits in place
label_prefix = "aethyme/"     # the entire safety mechanism for labels
label_areas = true            # aethyme/area:backend
label_surfaces = true         # aethyme/surface:auth
label_risk = true             # aethyme/risk:high
label_reviews = true          # aethyme/review:security, while one is outstanding
reserved = ["skip-review"]    # read, never written or removed
create_missing_labels = true  # `gh pr edit --add-label` fails on an unknown label
```

A shorter starting point, if the full file is more than the repository needs:

```toml
[review.trigger]
enabled = true

[[review.trigger.rule]]
name = "always-code-review"
require = ["code"]

[review.projection]
enabled = true
```

That records a code review on every change and shows it on the pull request,
with no agent started and no bot mentioned.

## What a rule can condition on

| Field | Type | Meaning |
| --- | --- | --- |
| `require` | list of strings | Review dimensions this rule demands. **Required**; a rule with an empty `require` is rejected at load. |
| `name` | string | Appears in the decision's `because`, so an operator can see which rule spent their quota. |
| `on` | list | Lifecycle transitions this rule fires on. Empty means any. |
| `paths` | list of globs | Matching any one path satisfies the condition. A renamed file counts under both its paths. |
| `areas` | list | `Area:` values the author declared. |
| `surfaces` | list | `Surface:` values the author declared. |
| `min_risk` | string | Declared `Risk:` at or above this level. |
| `from_fork` | bool | Only when the change comes from a fork. Forks are excluded outright unless `include_forks = true`; see below. |
| `first_time_contributor` | bool | Only when the author has not landed here before. |
| `authored_by_model` | bool | `true` only when a `Model:` trailer names one; `false` only when none does. |
| `models` | list | Only when the declared `Model:` is one of these, compared case-insensitively. |

**When a condition could not be read.** The provider can fail to say whether a
pull request comes from a fork or who its author is, and it stops listing files
at 3,000. A rule whose answer depends on what is missing is neither applied nor
dismissed: its `require` still asks for the review, with `not read: ...` in
`because`; it waives nothing; its labels and comment stay as the pull request
has them. A condition that certainly fails still settles the rule. The next
run that reads the answer decides, and a transition in `on` is not used up in
between when the fork status or the author was missing.

Dimension names in `require` are free strings. `code`, `security`,
`performance`, `data`, `conventions` are conventions, not an enum -- a
repository that wants `accessibility` or `i18n` simply names it and routes it.

`on` accepts `pull_request_opened`, `ready_for_review`, `reopened`,
`replacement_commit` (force-push, amend, rebase), `additional_commit`,
`base_retargeted`, `review_dismissed`, `scheduled`, and `manual`. A force-push
that rewrites the same logical change and a commit stacked on top of reviewed
work justify different responses, which is why they are separate values rather
than one "the head moved".

`merge_queue_entered` is **rejected at load**. Nothing a tick can ask the
provider distinguishes it, so a rule waiting for it would never fire -- and
configuration that looks active and is dead is the exact failure this whole
vocabulary exists to avoid. The error names the rule and the trigger:

```
.aethyme/config.toml: review.trigger rule 3 waits for `merge_queue_entered`,
which no tick can report; remove it from `on` or the rule will never fire
```

`min_risk` ranks `none` below `low`, `low` below `high` and `critical`. An
unrecognised value ranks *above* `low`: a typo in a risk trailer escalates
rather than silently downgrading.

### Fork pull requests

A pull request whose head lives in another repository (`isCrossRepository`) is
**not reviewed by default**. Its diff is written by someone with no standing in
this repository, and a Chau7 reviewer reads that diff on the operator's machine:
any instruction hidden in it is input to an agent. The rules still match -- the
eligible list shows which ones, each with an `excluded` reason -- but every
resulting decision is a `skip` whose `why` says the pull request is from a fork
and names the key, so a withheld review is not the same value as "no review
needed". The pull request's Aethyme comment shows those dimensions as skipped.

When the provider does not say whether the pull request comes from a fork, it is
not taken for one of ours: each decision is a `defer` that says so, the eligible
entry carries `undetermined`, and running the review again settles it. With
`include_forks = true` the answer changes nothing, so the review is requested.

```toml
[review.trigger]
include_forks = true   # review forks under the same rules as everything else
```

With it set, forks are ordinary changes and `from_fork` rules apply. Author
declarations (`Review:` trailers) are withheld along with everything else when
it is not, since a fork's author writes those too.

## How the coder supplies classification

A commit trailer. It costs the agent writing the commit nothing -- it is
already writing a commit message, and it already knows what it just changed --
and it needs no extra turn, no API call, and no schema the author has to look
up.

```
feat(broker): coordinate the write path

Problem: ...
Decision: ...

Area: backend
Surface: auth
Risk: high
Review: security
Model: claude-opus-5
```

| Trailer | Effect |
| --- | --- |
| `Area:` | Matched by a rule's `areas`; labelled `aethyme/area:<value>`. |
| `Surface:` | Matched by a rule's `surfaces`; labelled `aethyme/surface:<value>`. |
| `Risk:` | Compared against `min_risk`; labelled `aethyme/risk:<value>`. |
| `Review:` | Asks for a dimension directly, with no rule required. |
| `Model:` | Matched by a rule's `authored_by_model` and `models`. Not labelled: who wrote a change is the author's to disclose, not Aethyme's to publish. |

Values are comma-separated and case-insensitive. Trailers may appear anywhere
in the body, and are merged across every commit in the change -- the highest
risk wins, the areas union, and the first `Model:` declared wins, because a
later commit that names a different model must not be able to relabel work
somebody already declared.

`Model:` is a **declaration, not a detection**. `Co-Authored-By` is the
lookalike and is deliberately not read: it is written by convention, carries a
display name rather than a stable identifier, and appears on commits a model
only helped with. A rule that refuses to let a model review its own output must
not fire on a guess, so this is populated only when an author says so outright
-- and, like every other trailer, it can only ever add a review.

**A declaration can add a review; it can never remove one.** Eligibility is the
union of what the author asked for and what the rules require, never the
intersection. The classification is unverified -- it is one line of text an
author typed -- so treating it as a floor means a mistaken or gamed trailer
costs one unnecessary review and nothing worse. A change to a guarded path gets
its security review whatever the trailer says.

To get agents in a repository to write these trailers, add the instruction to
`.aethyme/overrides/agents.json` and rerun `aethyme deploy --repo
"$PWD"`. Trailers are not part of the default generated agent instructions,
because a repository that has not enabled `[review.trigger]` would be asking
its agents for metadata nothing reads.

## Running a review right after a push

Nothing runs a review on its own: something has to call `review run` or
`review tick`. A repository whose work is published through `aethyme broker
push` can have that push do it:

```toml
[review]
run_on_push = true             # default false
run_on_push_budget_secs = 60   # 1..=600
```

After `broker push --session <id>` publishes a session branch that has an open,
non-draft pull request (one `--pr` just opened, or one that already exists),
the broker runs `broker advanced review run --session <id> --repo <owner/name> --pr <n>
--from-provider` for exactly that pull request: classification, projection,
and rule actions, through the same coordinated lane and ref guard as a tick.
Repeating a push with the same content changes nothing, because the projection
and rule comments edit their own marked comment in place.

The push never fails because of it. A draft or a branch with no open pull
request is reported as skipped. A run that fails is reported with the exact
command to rerun it. A run still going at the budget is left to finish in the
background, never killed, because a coordinated write cut in half would leave
an outcome nobody can vouch for; its output goes to
`.aethyme/logs/review-on-push-pr<n>.log`. `push --json` carries what happened
as `review_run`.

A pull request pushed outside the broker is not reviewed this way; schedule
`broker advanced review tick` for those.

## Scheduling, which is a separate question

Eligibility is a pure function of the change. Scheduling is a function of
history, and fusing the two is most of why always-on review over-fires: a
predicate answers *whether* a change deserves a review, but what burns a quota
is *how often*.

`schedule` is consulted per dimension, with `default_schedule` as the fallback:

- `debounce_seconds` -- the minimum gap between two reviews of one dimension on
  one pull request. Inside the window the decision is `defer`, which the next
  tick reconsiders, not `skip`, which is settled.
- `max_per_pull_request` -- the cap that matters on a long-lived branch.
  Without it a pull request with forty pushes spends forty security reviews and
  starves every other pull request in the repository. `0` means no cap.
- `always_on_new_head` -- re-review when the head moves even past the cap. Off
  by default, because the cap exists precisely to survive an active branch. It
  says *head*: a base that moved does not lift the cap, or `head_and_base` on a
  busy trunk would become one review per merge, with no ceiling at all.
- `freshness` -- what invalidates a completed review of this dimension.

A dimension that already ran against the current head, and whose `freshness`
has nothing further to say, is skipped outright before any of these is
consulted.

### What makes a review stale

One rule applied to every dimension is the thing `freshness` exists to stop,
and the failure it prevents is specific. `Aeptus/mockup`'s PR #619, on
2026-09-11, carried a completed security review bound to its own current head.
A staleness rule derived from timestamps called that review stale anyway, the
only way to clear the flag was a re-run, and the provider's security-review
quota was already spent. The pull request was permanently unmergeable while
holding exactly the evidence it was being blocked for. Across ten open pull
requests, zero merge-queue trains ran for about 48 hours, and the only unblock
available was a blanket override that waives *every* dimension -- so clearing a
stale code review silently cleared security too.

| `freshness` | A completed review stays valid until |
| --- | --- |
| `head` (default) | the head SHA changes |
| `head_and_base` | the head SHA changes, **or** the base commit moves |

Which dimension wants which is a judgement about what the review was looking
at. When the base moves, what a *code* diff means changes: the same lines now
sit on top of code the reviewer never saw. A *security* finding surface is
mostly the head's own content, and advancing the base does not retroactively
introduce a vulnerability into code already reviewed at that exact SHA. So
`code` is the dimension worth declaring `head_and_base` for, and `security` is
the one that should stay `head`.

The accepted cost of `head` on a security dimension is real: a head-bound
review can miss an interaction between newly-arrived base code and
already-reviewed head code. CI gates the merged result, so review is one signal
among several rather than the sole guard. A repository that wants the stricter
reading declares `head_and_base` and pays for it in re-reviews.

Three rules follow from how this is decided, and each is load-bearing:

- **`head` is the default for every dimension**, so a repository that never
  writes this key keeps exactly the behaviour it had.
- **A base that cannot be compared counts as moved.** A ledger row written
  before schema v36 has no recorded base, and a caller that cannot resolve
  today's base supplies none. Either way the question -- is the base *proven*
  unchanged -- is unanswered, so the scheduler requests fresh evidence.
- **The base is a commit, never a timestamp.** A clock-derived floor is what
  produced #619's deadlock. `review run` records the base SHA each review was
  requested against and compares SHAs. For GitHub it uses the live target
  branch tip. A provider-driven run with an unavailable target reports the
  base as unknown, even when a local tracking ref exists.

The router records this observed base on the review request. A completed
request is still keyed by pull request, dimension, and head. Automatic
same-head re-review after a base move needs a base-bound review attempt and
completion contract.

The disposable Playground exercise checks the recorded base and the
unproven-base telemetry using the public CLI:

```bash
python3 packages/aethyme-eval/benchmarks/performance/broker_review_live_base.py \
  --binary /absolute/path/to/aethyme \
  --output /absolute/path/to/new-playground-evidence
```

## Backends

| `backend` | What it does | Needs |
| --- | --- | --- |
| `chau7` | Spawns a terminal agent in its own workspace under `workspace_root`, with a generated prompt naming the pull request, the head, and the dimension. | -- |
| `provider_comment` | Mentions a review bot on the pull request and lets it answer there. | `mention` |
| `record` | Records the request and performs nothing. CI still runs. | -- |

`record` is the default route, because it is the only backend that cannot
surprise an operator with a process or a comment.

`max_concurrent` is per dimension, repository-wide. Separate budgets are what
keep one backlogged dimension from silencing the others: a security review
queue at its limit does not stop a code review being requested.

`stale_after_minutes` is what keeps that budget from being spent permanently.
A slot is released by whoever reports the outcome, and nothing guarantees
anyone does -- a Chau7 tab gets closed, an adapter crashes, a review bot is
uninstalled mid-review. Each tick of `review run` first gives up on any review
of that dimension whose row has not been touched in the window, marks it
`abandoned`, and asks again. It is measured from the last update rather than
from the request, so a reviewer that reported `running` an hour ago is left
alone. `0` disables it, for an operator who would rather wedge than re-ask.

The default is six hours: long enough that a slow review is not interrupted,
short enough that a dead one is not waited on for a working day. Expiries show
up under `expired` in the `review run` report, and one there every tick means
something starts reviews and never reports back -- worth more attention than
the retry it causes.

A Chau7 review whose workspace already has a live tab is deferred rather than
started again. The check is on the directory, not the branch -- a tab that has
wandered onto another branch is still occupying that workspace, which is the
reason not to spawn a second one.

### When the provider refuses

A spent provider quota is the one refusal that a retry cannot clear, and it is
also the state that produced the `Aeptus/mockup` deadlock on 2026-09-11: ten
pull requests blocked on a dimension whose only exit was a re-run, and the
re-run was the unavailable thing. The only unblock was a blanket maintainer
override, which waives the review rather than performing it.

`on_refusal` declares an escape, keyed by the refusal class the ledger
recorded:

```toml
[review.routing.route.code]
backend = "provider_comment"
mention = "codex"

[review.routing.route.code.on_refusal.quota_exhausted]
backend = "chau7"
max_concurrent = 1
```

The classes are the ones in the ledger's `detail` column: `quota_exhausted`,
`rate_limited`, `provider_error`, `unknown`. Declare only the ones worth
escaping. `rate_limited` and `provider_error` clear themselves by waiting, so
an edge on those spends an agent on a refusal a retry would have fixed for
free -- `quota_exhausted` is the one that genuinely has no other exit.

Four rules, and each exists because its absence is a silent failure:

- **A refusal edge is never taken for the first attempt.** It is selected by
  how the *previous* attempt at that dimension ended, read from the ledger.
- **Only the immediately previous attempt counts.** Once any later attempt
  exists -- requested, running, or satisfied -- the refusal is history and the
  route reverts. Without this a single quota refusal would pin the dimension
  to the expensive backend for the life of the pull request.
- **A fallback has no fallback.** There are no chains; the escape is one hop.
  Nesting an `on_refusal` inside one is a parse error, not a silently ignored
  key.
- **A fallback must differ from the route it escapes.** Falling back to the
  backend that just refused reads as a configured recovery and behaves as a
  second refusal. Refused when the policy loads. The mention is part of the
  identity, so one bot falling back to a different bot is a real edge and is
  allowed.

The fallback carries its own `max_concurrent` and `stale_after_minutes`
because the backends are not interchangeable in cost. Two concurrent provider
mentions are two comments; two concurrent `chau7` reviews are two agents on
the operator's machine. A fallback that inherited the provider's slot count
would inherit a number chosen for the cheap case.

Reviewer independence is worth a thought before writing one of these. A local
reviewer running the same model that authored the code has correlated blind
spots exactly where review is supposed to be independent. The ledger records
which backend answered, so the correlation is at least visible when it
happens.

## What the pull request shows

**One comment, edited in place.** Aethyme finds its own comment by an HTML
marker (`<!-- aethyme:review -->`) and edits that one, rather than appending.
The body is a pure function of the record, so re-rendering after a crash is
byte-identical and costs at most a no-op edit.

```markdown
<!-- aethyme:review -->
### Aethyme review

- ○ **code** — requested
- ○ **security** — requested

**Declared by the author**
- Area: backend
- Surface: auth
- Risk: high

<sub>For commit `9f3c1a2b...`. Maintained by Aethyme.</sub>
```

**Labels, namespaced.** Every label Aethyme writes starts with `label_prefix`.
A label outside the prefix is somebody else's and is never touched, which is
what stops the broker getting into a label-flap with CI or with a human over
the same name.

`reserved` names suffixes *inside* the prefix that Aethyme reads and never
writes or removes. This is the distinction between a recomputable label and a
decided one: `aethyme/area:backend` can be deleted and rederived from a trailer
still in the commit, but a human's `aethyme/skip-review` has no source to
rederive from -- once written, it *is* the source. Without `reserved`,
reconciliation would see an unrecognised label under its own prefix and
helpfully delete the only record of that judgement.

## How large and how risky a change is

The broker measures every change it plans or runs (#584), so a pull request can
be flagged without anyone declaring anything. `review plan` reports the
measurement under `change`:

| Field | Meaning |
| --- | --- |
| `size` | `files_changed`, `lines_added`, `lines_deleted`, `churn`. Files the **base** commit's `.gitattributes` marks `linguist-generated`, and lockfiles, are left out and listed under `size.excluded`; a change cannot mark its own files generated. Binary files count as files with no lines. |
| `signals` | Each with the evidence that set it: `sensitive_paths`, `contract_surface` (`clear`, `touched` with the symbols, or `unknown` when no diff text could be scanned), `gate_policy` (`.aethyme/gates.toml`, `.aethyme/config.toml`), `workflows` (`.github/workflows/**`), `migrations`, `dependency_manifest`, `from_fork`, `first_time_contributor`, `authored_by_model`. |
| `tier` | `trivial`, `normal` or `large`, from the thresholds below. |
| `computed_risk` | `high` for sensitive paths, a touched contract, gate policy, workflows, migrations or a fork; `low` for dependency manifests, a first-time contributor or a `large` change; otherwise `none`. |
| `risk`, `risky` | The computed risk raised by a higher `Risk:` declaration -- a declaration never lowers it -- and whether that is `high` or above. |
| `reasons` | One sentence per conclusion. |

`signals.unknown` lists inputs that could not be determined -- `contract_surface`
when no diff could be scanned, `generated_attributes` when the base
`.gitattributes` could not be read (every file then counts). An unknown input
does not raise the risk label, but it never counts as clear for anything that
relaxes review.

Thresholds and paths are configuration:

```toml
[review]
# Above this pull-request size (#239), a change is `large`. Default: warning,
# with limits of 14 files and 999 changed lines.
pr_size = { max_files = 14, max_changed_lines = 999, level = "warning" }

[review.classification]
trivial = { max_files = 3, max_changed_lines = 40 }   # the default
sensitive_paths = ["crates/*/src/auth/**"]           # empty by default
migration_paths = ["**/migrations/**"]               # the default
exclude_paths = []                                   # left out of the size
exclude_lockfiles = true                             # the default
contract_doc = "packages/aethyme/docs/architecture/cross-process-consumers.md"
```

`level` accepts `warning` (the default), `error`, or `off`. A warning is shown
after `broker push --pr`; error mode refreshes and measures the change before
publishing, and refuses the push if it exceeds either limit or cannot be
measured. `off` suppresses the size finding while the `large` tier remains
available to review rules and projection.

**By default this only flags.** With `[review.projection] enabled = true`, the
pull request gets `aethyme/size:<tier>` and `aethyme/risk:<level>` labels
(`label_size`, `label_risk`) and one line in the owned comment:

```markdown
Size **large** (41 files, +1203/−88); risk **high** — signals: workflows, contract_surface
```

Nothing else follows from the measurement: no review is requested, no bot is
mentioned and no waiver is written unless a rule says so. Generated agent
guidance states `pr_size` only when a repository wrote it.

## File rules: functions and lines per code file

`[review.file_rules]` is **on by default in every repository**. `broker push`
(every push, with or without `--pr`) and `broker submit` measure each code file
the change adds or modifies, from its committed content, against the merge base
with the default branch's tracking ref. Submit measures after automatic
catch-up, so the report covers the updated head even when the combined
edits first cross a limit. The policy comes from the default branch.

- **Functions per file** (`max_functions = 4`, `functions_level = "error"`).
  Functions are what `aethyme quality code-shape` counts as callables:
  top-level functions, functions assigned to top-level variables (React
  components included) and methods declared directly in top-level classes.
  Nested callbacks and inner helpers do not count. It is a ratchet: a file
  blocks when it holds more than the limit **and** it is new in the change or
  holds more than at the base. A file already over the limit that did not grow
  is grandfathered, and shrinking one always passes. A moved file is measured
  against its old path when Git detects the rename; detection uses a 30%
  similarity threshold (`-M30%`, Git's default is 50%) and a rename limit of
  20,000, so a moved and partly rewritten file keeps its base.
- **Lines per file** (`max_lines = 400`, `lines_level = "warning"`). Lines are
  code lines (`source_lines`): blank and comment-only lines do not count. A
  file over the limit that is new in the change, or whose code lines grew,
  warns that it may be too long; a long file the change did not lengthen is
  not reported. In `error` mode the same file blocks.

```toml
[review.file_rules]
max_functions = 4            # the default
functions_level = "error"    # error (default) | warning | off
max_lines = 400              # the default, in code lines
lines_level = "warning"      # warning (default) | error | off
rust = false                 # the default; true also measures .rs files
exclude_paths = []           # extra path globs left out
```

Absent configuration is these defaults. **Only a measured violation
refuses.** A blocking finding refuses `broker push` before anything is pushed
and `broker submit` before any gate runs, listing each file with its base and
head counts (or `new file`) and the limit. Split the file into modules of at
most the limit; an already-oversized file only needs to not grow.

- Unknown keys, a level other than `error`, `warning` or `off`, and a limit of
  zero are reported loudly as a warning that names the parse error, never as a
  refusal: the policy is read from the default branch, so refusing would also
  refuse the push that fixes it. Each key that parses keeps its value; every
  other key uses its default until the table is fixed.
- A change that cannot be measured (no merge base, a Git failure) is pushed
  and submitted with a warning that the rule was not enforced
  (`"measured": false`).
- A file larger than 1 MiB at the head is not measured; one warning line names
  it. A base larger than 1 MiB counts as a partial measurement.

The change is measured from the merge base of the head and the default
branch's tracking ref or, for a session stacked on a published parent, the
parent's remote branch (the base `[review.boundaries]` uses), so the parent's
files are not charged to the child.

Only languages the measurement parses are checked: `.ts`, `.tsx`, `.js`,
`.jsx`, `.mjs`, `.cjs` and `.py`. Every other file is skipped, Rust included
unless the repository sets `rust = true`.

With `rust = true`, `.rs` files are measured under the same limits, levels and
ratchet, from both sides of the change. Functions are free functions and methods
with bodies, including those in inline modules and trait default methods; nested
functions, closures and unexpanded macros do not count. Test code does not count:
`tests` directories, `tests.rs`, `*_test.rs`, `*_tests.rs`, and items marked
`#[test]`, `#[tokio::test]`, `#[cfg(test)]` or `#[cfg(all(test, ...))]`. A
test-support module in a file of its own under another name is counted.
`target` directories are skipped. A broker released before this key warns that
it is unknown and leaves Rust unmeasured, so update every binary that pushes to
the repository.
Left out by default: any path with a `__tests__`, `__mocks__`, `mocks`,
`__snapshots__`, `tests`, `test`, `spec`, `e2e`, `generated`, `vendor`,
`third_party`, `node_modules`, `dist`, `build`, `out`, `.next`, `coverage`,
`fixtures`, `__fixtures__` or `migrations` directory; `*.test.*`, `*.spec.*`,
`*.stories.*`, `*.mock.*`, `*.generated.*`, `*.min.js`; `*.d.ts` (and `.d.mts`,
`.d.cts`); Python `test_*.py`, `*_test.py`, `conftest.py`, `*_pb2.py` and
`*_pb2_grpc.py`. `exclude_paths` here and `[review.classification]
exclude_paths` are left out too. They use the `[review]` path-glob syntax:
`*` matches exactly one whole path segment, `**` any number of segments, and
everything else is literal, so a partial-segment glob such as `*.gen.ts` or
`src/*.gen.ts` matches nothing. Name directories or whole files instead:

```toml
[review.file_rules]
exclude_paths = ["src/legacy/**", "web/*/codegen/**", "scripts/one_off.py"]
```

The bundled grammars can reject valid modern syntax (tree-sitter-typescript
0.23 rejects TypeScript 5's `export type * from '...'`). Such a file is measured
from its well-formed top-level nodes and reported as partial: a warning that it
could not be fully parsed and its function count may be low, never a block. A
partial base measurement cannot prove growth either, so it also only warns.

`broker push --json` reports the measurement as `file_rules`, and
`broker submit --json` carries the same object (with `"submitted": false` when
it refused). `broker submit batch` runs no file-rule preflight: every member
session's own `broker push` and `broker submit` already ran it. Generated agent guidance states the rule in every broker
repository, with the repository's own limits.

## Boundaries: what one pull request must not mix

`[review.boundaries]` names groups of paths and says which groups may travel
in one pull request. By default a pull request may touch **one** group. The
broker measures every change against it, deterministically: the same
configuration and the same paths give the same answer, with no provider read.

```toml
[review.boundaries]
level = "warning"             # warning (default) | error | off
groups = { backend = ["backend/**"], frontend = ["frontend/**"], docs = ["docs/**"] }
shared = ["contracts/**"]     # paths that never count toward any group
allow = [["backend", "docs"]] # group sets allowed together; default: one group per PR
exempt_labels = ["aethyme/boundary-exempt"]
forbid_imports = [["frontend", "backend"]] # optional: see "Forbidden imports"
```

**Exact semantics**

- A path counts toward **every** group whose globs match it, so groups may
  overlap. A path in no group is neutral and never matters.
- A path matching `shared` counts toward no group, even one whose globs also
  match it.
- A rename counts both its source and its destination, so moving a file from
  `backend/` into `frontend/` touches both groups.
- Lockfiles, files the base commit's `.gitattributes` marks
  `linguist-generated`, and `[review.classification] exclude_paths` are left
  out, exactly as they are left out of the size (`size.excluded`).
- The touched groups are **allowed** when at most one group is touched or when
  they are a subset of one `allow` set (`["backend", "docs"]` allows
  backend-only, docs-only and both, never frontend with either). Otherwise the
  change is **crossed**. A change whose file list is incomplete (the provider
  truncated it) is **unknown**: no path-based conclusion is drawn from a
  partial list.
- Globs are `**` (any number of segments, including none), a whole-segment `*`
  and literal segments. `*.ts`, `a**`, `[ab]`, `{a,b}`, `?`, a leading or
  trailing `/` and `..` are rejected at load, because the matcher would
  silently never match them and the boundary would never fire. Group names are
  lowercase letters, digits, `-` and `_`.
- Unknown keys, an unknown `level`, an `allow` entry naming a group that does
  not exist or listing fewer than two groups, and an empty group are errors
  when the configuration loads.
- `off` still measures (so rules can condition on groups) but shows, labels and
  enforces nothing.

`review plan --json` reports the measurement as `change.boundary`:
`status` (`allowed`, `crossed` or `unknown`), `level`, `groups_touched`,
`examples` (up to three counted paths per group), `neutral_paths`,
`allowed_by`, `exemptions[]` and `reason`. With
`[review.projection] enabled = true` a crossed change gets the
`aethyme/boundary:crossed` label and one line in the owned comment naming the
groups, an example path each, and any exemption. Text taken from the change is
rendered inert in the comment. A label you list in `exempt_labels` under the
projection's `label_prefix` is added to its `reserved` set automatically, so a
human's exemption label is never removed by reconciliation.

**Enforcement** is `level`:

- `warning` (default): `broker push --pr` prints the crossing after it
  succeeds, and the report carries it under `boundary`.
- `error`: `broker push --pr` fetches the default branch, measures, and
  **refuses before publishing** a crossed change. The refusal names the groups,
  example paths, the allowed combinations, how to split (one session and pull
  request per group, the dependent one stacked with `--stack-on`) and the
  exemption route. A stacked session is measured against its parent branch, the
  base its pull request targets, and only the commits above the parent are
  searched for a `Boundary-Exempt:` trailer, so a parent's crossing or
  exemption is neither charged to nor lent to the child. A change that cannot be measured is refused too, as with
  `pr_size`.

**Exemption** is never silent. Either a `Boundary-Exempt: <reason>` trailer on
any commit of the change (an empty reason declares nothing), or a pull request
label from `exempt_labels` (compared case-insensitively). The trailer counts
only in a commit's trailer block, the final paragraph when every line in it is
`Key: value`; the same words quoted in the body or in prose declare nothing. A
`[[review.trigger.rule]]` may not list a label that is in `exempt_labels`
(under the projection's `label_prefix` too): the configuration is refused at
load, because the rule would apply the exemption automatically. Either is recorded
under `boundary.exemptions[]` and shown in the owned comment and the push
output. A push has no pull request to carry a label until the first one opens,
so for the first push use the trailer; `broker push` reads the label of an
existing pull request only when it is about to refuse. An exemption never
changes the finding: the change is still `crossed`.

**Running it as a required check.** `boundary-check` needs no session and no
broker store, so a fresh CI checkout can run it. It exits non-zero in error
mode on an unexempted crossing or an unmeasurable change:

```text
aethyme broker advanced review boundary-check --base origin/main [--pr <n> --repo <owner/name>] [--label <name>]... [--worktree-policy] [--json]
```

The policy is read from `--base`, never from the change, so a pull request
cannot loosen the boundary it is checked against (`--worktree-policy` reads
the working tree to try a policy before it is merged). A base without
`[review.boundaries]` passes. Example workflow job, for a repository to add:

```yaml
boundaries:
  runs-on: ubuntu-latest
  if: github.event_name == 'pull_request'
  steps:
    - uses: actions/checkout@v4
      with: { fetch-depth: 0 }
    - run: >
        aethyme broker advanced review boundary-check
        --base origin/${{ github.base_ref }}
        --pr ${{ github.event.pull_request.number }}
        --repo ${{ github.repository }}
      env: { GH_TOKEN: "${{ github.token }}" }
```

Run it on `labeled` and `unlabeled` events too if exemption labels should take
effect without a new push. Aethyme does not add this job to its own CI.

**Rules.** A `[[review.trigger.rule]]` can condition on the measured groups
with `groups_any` (at least one named group is touched) and `groups_all` (every
named group is touched). Like the other measured conditions, they never match an
unmeasured change; on an `unknown` one, whose file list is incomplete, the rule
asks for its reviews and does nothing else. A name that is not a configured
group never matches. They compose with the existing conditions, so a rule can label,
comment on, or require a review for a crossing:

```toml
[[review.trigger.rule]]
name = "backend-and-frontend"
groups_all = ["backend", "frontend"]
require = ["code"]
labels = ["needs-split"]
```

A crossing never enables an automatic waiver: a rule's `waive` is refused with a
reason under `rule_actions.refused_waivers` when the change's boundary is
`crossed` (exempt or not) or `unknown`.

### Forbidden imports

`forbid_imports = [["frontend", "backend"]]` says a file in group `frontend`
must not import a file in group `backend`. Each entry is `[from, to]`, one
direction; list both directions to forbid both. Both names must be configured
groups, an entry may not name one group twice or repeat, and `level` applies to
it as it does to the path check. A path in `shared` is in no group, so
importing shared code, or importing from it, is never forbidden.

**Only imports the pull request adds are reported.** The broker reads the
default branch's import map (`broker advanced main-graph`), brings it to the
merge base, compares what each file the change adds, modifies or renames
imports at the pushed head with what its old path imported there, and reports
the edges that are new and cross a forbidden direction. An import counts as
already there only if the same file, target and direction was already
forbidden under the *old* path's groups: a file moved into a group brings its
imports with it, so renaming `shared/client.ts` (which imports
`backend/db.ts`) to `frontend/client.ts` adds a frontend-to-backend edge. The
baseline is the merge base, not the map's commit, so an import `main` added
after the map was built is not blamed on the change. A stacked session is
compared with its parent branch. Debt already on the default branch is never
reported or refused, so a repository can turn this on without first paying it
down. Counted: `import`, `import type`, dynamic `import()`,
`export ... from` (a re-export is an import of its source, judged where it is
written, not again in every file that imports the barrel), and function-local
Python imports. Not counted: test mocks, Markdown links and strings naming
data files. An edge that reaches a forbidden group *through* a `shared` or
otherwise neutral barrel (`frontend` imports `shared/index.ts`, which
re-exports `backend/db.ts`) is not attributed to the importer: the frontend
file imports a shared file, which is allowed, and the barrel is the file that
imports the backend. Keep barrels that re-export a forbidden group out of
`shared`.

- `warning`: `broker push --pr` prints `Warning: N forbidden import(s) added`
  after it succeeds, and the report carries `boundary_imports`.
- `error`: `broker push --pr` **refuses before publishing** when the change
  adds a forbidden import nothing exempts, or cannot be checked because of
  itself (`unknown`, below). The refusal lists each edge (file, group, target,
  group, kind, specifier as written) or the reason.
- Exemption works as for the path check: a `Boundary-Exempt: <reason>` trailer
  or an `exempt_labels` pull request label, recorded under
  `boundary_imports.exemptions[]`.

**Unknown refuses; unavailable never blocks.** The check can fail to answer for
two different reasons.

- `unknown` means **the change itself** prevents the check, and the author
  controls it: the change touches a `tsconfig`, `package.json` or Python root
  marker (which changes how every file resolves), touches more files than the
  import map can be patched for (400), or a candidate file at the pushed head
  cannot be read in full (over 1 MiB, a specifier over 1024 bytes, or
  brackets nested past the parser's limit), so its imports would read as none.
  In `level = "error"` an `unknown` finding refuses the push, like the path
  check refuses a change it cannot measure, and the same exemption lifts it
  (`Boundary-Exempt:` trailer or `exempt_labels` label). `unknown_reason` says
  why.
- `unavailable` means **the cache** could not answer: no map yet, the map trails
  the merge base by more than 400 files, a resolution config differs between
  the map and the merge base because `main` changed it, or the answer is not
  ready within the import check's deadline (2 s). The push prints `Note: Forbidden
  imports were not checked: ...` and **even `level = "error"` lets the push
  through**: the import map is a derived, host-local cache, cold on a fresh
  machine and stale after `main` moves, and refusing on it would stop every
  push exactly when nothing is wrong. The gap is reported, never silent; build
  the map with `aethyme broker advanced main-graph build`.

`boundary-check` behaves the same way. In CI, a fresh checkout has no main
import map, so `boundary-check` there reports `unavailable` and **cannot
enforce `forbid_imports`**; the path groups are still enforced. To enforce
imports in CI, build the map on the runner first (`aethyme broker advanced
main-graph build`) or enforce it at push time on the machines that have one.

**Measuring the debt.** `aethyme broker advanced review boundary-check
--report-existing [--base <ref>] [--json]` lists the forbidden imports already
on the default branch: the total, the count per direction, and the first fifty.
`--base` only names where the policy is read from and defaults to `HEAD`. It
needs the map and fails without one, because that is the one answer it was
asked for.

**Agent guidance.** When the repository wrote `[review.boundaries]`, generated
agent guidance tells agents to keep each pull request to one group, and in
`error` mode that `broker push --pr` refuses a crossing. The wording comes from
the template source in `aethyme-enhance`; `off` states nothing. Run
`aethyme deploy` to refresh generated files.

## Acting on the classification

Rules in `[review.trigger]` can condition on the measurement and act on it
deterministically (#584). Same classification, same configuration, same head:
same actions, all visible under `rule_actions` in `review plan` before anything
runs, each naming the rule that caused it.

| Condition | Meaning |
| --- | --- |
| `min_tier`, `max_tier` | `trivial`, `normal` or `large`, inclusive. |
| `min_files`, `max_files`, `min_churn`, `max_churn` | Inclusive bounds on the measured size. |
| `signals` | Measured signals that must all be set. |
| `none_of_signals` | Measured signals none of which may be set. |
| `groups_any`, `groups_all` | `[review.boundaries]` groups the change touches: at least one, or all of them. See [Boundaries](#boundaries-what-one-pull-request-must-not-mix). |

A rule that states any of these never matches an unmeasured change.

| Action | Effect |
| --- | --- |
| `require = [...]` | Review dimensions, routed by `[review.routing]` as before (Chau7, a `provider_comment` mention such as `@codex`, or `record`). |
| `waive = [...]` | An automatic waiver per named dimension, bound to the head and written through the same ledger record as `review waive`, with a reason naming the rule and the measured values. A new head re-evaluates it. |
| `labels = [...]` | Extra labels under `label_prefix`, never a `reserved` one. |
| `comment = { template, key, on_unmatch }` | A pull request comment rendered from a `[review.comments.<template>]` template and kept current in place (#596). See [A rule's comment](#a-rules-comment). |

A rule needs at least one of `require`, `waive`, `labels` or `comment`.

```toml
# Ask the provider's bot to review large changes...
[[review.trigger.rule]]
name = "large-code"
require = ["code"]
min_tier = "large"

# ...and excuse the code review on trivial ones.
[[review.trigger.rule]]
name = "trivial-code"
waive = ["code"]
max_tier = "trivial"
```

**Guardrails the broker enforces, whatever the rules say:**

- No automatic waiver for a change carrying `from_fork`, `first_time_contributor`,
  `contract_surface`, `gate_policy`, `workflows` or `sensitive_paths`. The
  waiver is refused with a reason under `rule_actions.refused_waivers`, and a
  rule that requires one of those signals in `signals` is rejected at load.
- No automatic waiver when anything in `change.signals.unknown` could not be
  determined: an unscanned contract, unreadable base attributes, fork and
  first-time status the provider did not answer, or a file list shorter than
  the provider's own count. `review plan` is offline and never reads fork or
  first-time status, so it shows such a waiver as refused; only `review run`
  writes one.
- No automatic waiver when the change's `[review.boundaries]` finding is
  `crossed` (exempt or not) or `unknown`: a crossing is a reason for more review,
  never less. This holds for a rule that waives on `groups_all` too.
- Path signals see every path the change touches, including a rename's source,
  so moving a file out of `.github/workflows/` still counts as a workflow change.
- The waiver binds to the head that was classified. `review run` reads the head,
  then the file list and the diff, then the head again, and waives nothing if it
  moved: the measurements and the waiver are always about the same commit. The
  waiver is then listed as refused and the pull request does not show it.
- Rule terms are revalidated when a waiver is planned, not only at load.
- Only the dimensions a rule names: no wildcard, which is rejected at load.
- `require` beats `waive`: a dimension any rule or declaration requires on this
  change is never waived.
- A satisfied review is never replaced by a waiver, and a waiver is never
  written twice for the same head.

An automatic waiver appears on the pull request as the `waived` state in the
owned comment and the `aethyme/review:waived` label.

### A rule's comment

A rule can post a comment whose content is configuration, not code (#596).
Nothing is posted unless a rule declares one.

```toml
[[review.trigger.rule]]
name = "large-pr-heads-up"
min_tier = "large"
comment = { template = "large-pr", key = "size-heads-up" }

[review.comments.large-pr]
body = """
This pull request is **{{tier}}** ({{files_changed}} files, {{churn}} changed lines).
Please consider splitting it, or request a review: @codex review
"""
```

A large change then gets:

```text
<!-- aethyme:comment:size-heads-up -->
This pull request is **large** (1 files, 2000 changed lines).
Please consider splitting it, or request a review: @codex review
```

- **Variables are measured values only:** `tier`, `risk`, `files_changed`,
  `lines_added`, `lines_deleted`, `churn`, `signals`, `reasons`, `rule`,
  `pr_number`, `head` (the full 40-character head SHA the classification
  read), `head_short` and `base`. A template naming anything else, or a
  rule naming a template that does not exist, is rejected at load. No text the
  pull request controls (title, body, branch, commit messages) is ever
  interpolated, and values render inert: Markdown is escaped, line breaks
  become spaces, and `@` cannot mention anyone. A mention written in the
  template itself is the operator's and is kept, which is how a bot is
  summoned.
- **One comment per key and pull request.** It carries a hidden first line,
  `<!-- aethyme:comment:<key> -->`, is created on first match, edited in place
  when its rendering changes, and left alone when nothing changed, so an
  unchanged tick writes nothing. Keys are lowercase slugs and unique across
  rules.
- **`on_unmatch`** is `keep` (default: the comment stays as last rendered) or
  `delete` (removed when the rule stops matching).
- **Only the broker's own comments count.** A marked comment written by anyone
  other than the identity `gh` acts as is never adopted, edited or deleted. If
  that identity or the comments cannot be read, nothing is written.
- **Suppressed** on a fork's pull request unless `include_forks = true`, when
  fork status could not be read, and on a pull request carrying a
  `[review.projection] reserved` label such as `aethyme/skip-review`.
- `review plan` shows each rendered body and its `create`, `update`, `none`,
  `delete` or `suppressed` decision under `rule_comments`, and `review run`
  reports the same. Each write runs through the coordinated `gh` lane, whose
  operation journal records the rule and key in its reason.

## Trying a policy before switching it on

`aethyme broker advanced review plan` reads git and `.aethyme/config.toml`, and prints
what the repository would do. It writes nothing, needs no session, and does not
consult the provider.

```bash
aethyme broker advanced review plan --base aethyme/integration --pr 42
```

| Flag | Default | Meaning |
| --- | --- | --- |
| `--base` | `aethyme/integration` | What to diff against. |
| `--pr` | `0` | Pull request number to plan for. |

Policy comes from the repository's main checkout; the change comes from
whatever worktree you are standing in. Both appear in the report as
`policy_root` and `change_root`, so a surprising verdict can be traced to the
tree it was computed from.

Review spend, live Chau7 tabs, and everything only the provider knows -- the
lifecycle transition, whether the change is from a fork, whether the author is
new -- are the inputs it cannot get without a network, and the `assumptions`
array says so rather than guessing. It plans as if the change were a newly
opened pull request by a known contributor, not from a fork, which is the case
an operator is reasoning about while writing rules. `review run` replaces every
one of those assumptions with a reading.

With the configuration above, against a change touching `operations.rs` and
declaring `Area: backend` / `Surface: auth` / `Risk: high`:

```json
{
  "eligible": [
    { "review_type": "code", "because": ["always-code-review"] },
    { "review_type": "security", "because": ["security-sensitive-paths"] }
  ],
  "decisions": [
    { "action": "request", "review_type": "code", "because": ["always-code-review"] },
    { "action": "request", "review_type": "security", "because": ["security-sensitive-paths"] }
  ],
  "dispatch": [
    {
      "action": "mention_on_pull_request",
      "review_type": "code",
      "pull_request": 42,
      "body": "@codex please review this pull request for **code**. ..."
    },
    {
      "action": "spawn_chau7_review",
      "review_type": "security",
      "pull_request": 42,
      "workspace": "/repo/.aethyme/reviews/pr-42/security",
      "prompt": "Review pull request #42 (head `9f3c1a2b...`) for **security**. ..."
    }
  ],
  "projection": [
    { "action": "create_comment", "body": "<!-- aethyme:review -->\n### Aethyme review\n..." },
    { "action": "create_label", "name": "aethyme/area:backend", "color": "0e8a16", "description": "Declared area: backend" },
    { "action": "create_label", "name": "aethyme/review:code", "color": "5319e7", "description": "Review outstanding: code" },
    { "action": "create_label", "name": "aethyme/review:security", "color": "5319e7", "description": "Review outstanding: security" },
    { "action": "create_label", "name": "aethyme/risk:high", "color": "b60205", "description": "Declared risk: high" },
    { "action": "create_label", "name": "aethyme/surface:auth", "color": "1d76db", "description": "Declared surface: auth" },
    { "action": "add_labels", "names": ["aethyme/area:backend", "aethyme/review:code", "aethyme/review:security", "aethyme/risk:high", "aethyme/surface:auth"] }
  ]
}
```

Every `dispatch` and `projection` entry is a value, not an effect. The broker
decides; a separate adapter performs the transport. `add_labels` carries every
label in one entry so six labels become one `gh pr edit`, rather than six
queued writes behind the same repository lock.

## Performing it

`aethyme broker advanced review run` is `review plan` with the assumptions replaced by
facts, followed by the effects.

```bash
aethyme broker advanced review run --session 408 --repo owner/name --pr 42 \
    --tabs-file /tmp/tabs.json
```

| Flag | Default | Meaning |
| --- | --- | --- |
| `--session` | required unless `--dry-run` | Whose coordinated writes these are. |
| `--repo` | required | `owner/name`, for the ledger and the GitHub writes. |
| `--pr` | required | The pull request to act on. |
| `--base` | `aethyme/integration` | What to diff against. |
| `--tabs-file` | none | A Chau7 `tab_list` snapshot, as JSON. |
| `--from-provider` | off | Read the changed paths and commit trailers from `gh` instead of the working tree, so the command works from anywhere. |
| `--dry-run` | off | Plan against real facts and stop. Needs no session and takes no write lock. |

Each of `review plan`'s three assumptions becomes a reading:

| Assumption | Replaced by |
| --- | --- |
| nothing spent on this pull request | the `review_requests` ledger |
| no reviews in flight | the same ledger, plus the tab snapshot |
| no labels and no Aethyme comment | read-only `gh pr view --json labels,comments` |

An absent `--tabs-file` means "no tabs", which is the safe reading rather than
an error: routing then defers every Chau7 review instead of spawning into a
workspace it cannot see, and the run still records, mentions bots, and projects.
That is what makes `review run` usable from a scheduler with no Chau7 access at
all.

### Where the trigger and the facts come from

`on`, `from_fork`, `first_time_contributor` and `authored_by_model` are facts
about a pull request, not about a diff, so `review run` reads them from the
provider rather than inventing them. Pass `--from-provider` and it takes the
commit trailers from `gh pr view --json commits` and the changed paths, renames
included, from every page of `gh api repos/{owner}/{name}/pulls/{n}/files` too,
which is what makes the command usable from a directory that is not the pull
request's checkout. If either cannot be read, nothing is decided and the command
fails; run it again.

| Fact | Source |
| --- | --- |
| `on` | compared against `pull_request_observations`, the row holding what the last tick saw |
| `from_fork` | the provider's `isCrossRepository`; unknown when it does not answer |
| `first_time_contributor` | `gh api repos/{owner}/{name}/pulls/{n} --jq .author_association`; unknown when it does not answer |
| `authored_by_model` | the `Model:` trailer on the change's commits |

The transition is **derived by comparison**, not reported by a webhook. Each
tick fetches the head, base, draft flag, state, and dismissed-review count, and
names the transition against the row the previous tick left behind:

| Seen | Reported |
| --- | --- |
| nothing -- never observed | `pull_request_opened` |
| was closed, now open | `reopened` |
| was draft, now not | `ready_for_review` |
| more dismissed reviews than before | `review_dismissed` |
| a different base | `base_retargeted` |
| a head that descends from the old one | `additional_commit` |
| a head that does not | `replacement_commit` |
| nothing changed | `scheduled` |

Several of these are true at once on a busy pull request -- leaving draft
usually arrives with commits -- and the order above is the precedence: the first
match is the most informative thing to have happened. `git merge-base
--is-ancestor` is what separates a stacked commit from a rewrite, and an
unknown answer reports `replacement_commit`, which is the direction that
re-reviews rather than assumes reviewed work is still reviewed.

The observation is written **after** the tick has acted, never before. Recording
it first would mean a tick that crashed halfway had already declared the
transition handled, and the next tick would derive `scheduled` from its own
unfinished work -- losing the event instead of retrying it. Retrying is cheap
because the ledger's unique index makes a duplicate request a no-op.

### Running it on a schedule

`review run` acts on one pull request. `review tick` sweeps a repository:

```bash
aethyme broker advanced review tick --session 408 --repo owner/name --limit 20 \
    --tabs-file /tmp/tabs.json
```

It lists open pull requests oldest first, runs `review run --from-provider` on
each, and prints one report for the sweep. Oldest first so a repository with
more open pull requests than `--limit` makes progress on a fixed set instead of
re-routing whatever happens to be newest and never reaching the rest. A pull
request that fails is recorded in the report with its error and skipped: one
unreachable pull request must not decide that none of the others get reviewed.

**This is the whole scheduler.** The broker starts no background poller, here or
anywhere else -- a daemon is a second thing to supervise, it holds the
machine-wide database open, and it fails silently. One bounded foreground pass
is something cron, a CI step, a git hook, or a person can run, and its failure
is visible wherever it was run from.

```cron
*/10 * * * * cd /path/to/repo && aethyme broker advanced review tick --session 408 --repo owner/name
```

### Starting the Chau7 reviews

`chau7_handoff` is the one thing the broker hands off, and
`scripts/adapters/chau7-review-adapter.py` is the shipped consumer:

```bash
packages/aethyme/scripts/adapters/chau7-review-adapter.py \
    --session 408 --repo owner/name --repo-path /path/to/repo
```

It takes a `tab_list` snapshot, runs `review tick` with it, and for each handoff
checks the pull request's head out into the workspace, fills the handoff's
outbox, opens a Chau7 tab there, runs the reviewing agent with the prompt, and
closes the row:

- started: `review state --state running`
- could not start: `review state --state abandoned --note "<why>"`, which is the
  one revivable state, so the next tick asks again
- the adapter itself died in between: the row stays `requested` and the route's
  `stale_after_minutes` reclaims it

Every git write it makes -- fetching the pull ref, adding and removing the
review worktree -- runs through `aethyme broker advanced git`, because a review workspace
is a shared-git mutation like any other. The workspace path *is* the identity of
an in-flight review, which is why a workspace already sitting on the right
commit is reused and one sitting on anything else is replaced: reviewing the
wrong commit is worse than not reviewing.

#### The reviewer holds no credentials

A reviewer reads a diff somebody else wrote, so "do not push" in its prompt is
an instruction the diff can countermand. The control is that it has nothing to
push with. Every handoff carries a `sandbox`:

- `outbox` -- `<workspace>.review/`, a sibling of the checkout so nothing
  written there is an edit to the branch. The adapter recreates it per spawn
  and writes `pr.diff` (`gh pr diff`) and `pr.json` (`gh pr view --json`) into
  it with its own read-only `gh` calls.
- `gh_config_dir` -- an empty directory inside the outbox.
- `command_prefix` -- an `env` invocation the adapter puts in front of the
  agent command. It unsets `GH_TOKEN`, `GITHUB_TOKEN`, `GH_ENTERPRISE_TOKEN`,
  `GITHUB_ENTERPRISE_TOKEN` and `SSH_AUTH_SOCK`; points `GH_CONFIG_DIR` at the
  empty directory so `gh` finds no login; sets `GIT_TERMINAL_PROMPT=0` and
  `GIT_ASKPASS`/`SSH_ASKPASS=/usr/bin/false`; empties `credential.helper`
  through `GIT_CONFIG_COUNT` so the keychain is never asked; and gives git an
  `ssh` that ignores `~/.ssh/config` and key files. It goes on the command, not
  the adapter's environment, because a Chau7 tab starts from the operator's
  login shell.

The reviewer writes its review to `review.md` in the outbox (and an empty
`request-changes` file when a finding meets `request_changes_at`), then closes
its row with `review state`, which needs no GitHub access. On the next tick the
row has settled, the teardown is planned, and the adapter posts `review.md`
with the teardown's `post_comment_args` or `post_request_changes_args` through
`aethyme broker advanced gh` before closing the tab. A failed post keeps the tab open so
the next tick retries it; a posted file is renamed `review.md.posted`, so a
repeated teardown never posts twice. `[review.reporting] coordinated` is no
longer consulted: the adapter always posts through the coordinated lane.

This is scoping, not a sandbox. The reviewer still runs as the operator's OS
user, so an agent with unrestricted shell access could read a login from the
keychain or from a plaintext `hosts.yml` itself. Run the agent under its own
sandbox as well (Codex's `workspace-write`, Claude Code's permission modes);
the environment above removes the credentials the reviewer would otherwise
hold without asking for them.

The adapter verifies `git rev-parse HEAD` against the handoff's full head SHA
after both reuse and fresh checkout, immediately before it opens the reviewer
tab. A failed proof abandons that review request for a later tick; it never
starts an agent in an unlabelled revision. Do not create a review session with
`aethyme broker start --task "review workspace" --short-name "Review" --pull-request 42`: ordinary
starts are anchored to the integration tip and the explicit pull-request target
is refused. Use this routed adapter, or create a detached PR-head checkout
yourself and verify its exact head first. Task text remains free-form and is not
used as a review classifier.

### Which agent performs it

The adapter's `--agent` is a command prefix, and the prompt is appended to it as
one quoted argument. Anything that reviews when handed a prompt on the command
line works; nothing in the broker or the adapter names a model.

Aethyme reviews its own pull requests with Codex Luna, and
`scripts/adapters/codex-luna-review.sh` is the one file that says so:

```bash
packages/aethyme/scripts/adapters/codex-luna-review.sh --session 416
packages/aethyme/scripts/adapters/codex-luna-review.sh --session 416 -- --dry-run
```

It wraps the adapter with three choices worth naming, because each is a failure
you would otherwise diagnose from an empty tab:

- `--approve-for-me`. Nobody is sitting at the tab. A reviewer blocked on an
  approval prompt holds its concurrency slot until `stale_after_minutes`
  reclaims it, and the symptom is a review that never appears rather than one
  that failed.
- `--sandbox workspace-write` with `network_access`. The reviewer reads the
  diff from its outbox and reaches the broker only to close its row; the
  adapter posts the result. Its checkout is a detached throwaway, so writes
  there cost nothing, and the rest of the filesystem is not part of reviewing a
  pull request.
- A PATH with the machine's `git` wrappers stripped. The broker resolves an
  honest `git` for itself (#176, #178); a reviewer typing `git diff` by hand has
  no such protection and would review bytes nobody wrote.

### Recorded before performed

Every review is written to the ledger before anyone is asked to do it. The
ordering is deliberate and it is not free: a crash between the two costs a
review that was recorded and never performed. The alternative -- perform first,
record after -- costs two reviewers on one pull request, and a missed review is
recoverable because CI still runs.

The ledger's unique index on `(repository, pr_number, review_type,
head_commit)` is what makes that durable rather than merely intended. A
re-running executor writes the same row, learns it already existed, and does not
spawn a second reviewer. `already_recorded` in the report names every review
that took that path.

### The one thing it hands off

GitHub writes go through `run_coordinated_operation`, which is the same
authorization and locking any `aethyme broker advanced gh` takes. Chau7 spawns do not:
the broker has no Chau7 client and does not grow one. They come back in the
report as `chau7_handoff`, for an adapter with Chau7 access to start:

```json
{
  "performed": true,
  "already_recorded": [],
  "github_operations": [
    { "purpose": "request the code review from the provider bot", "operation_id": 91, "success": true },
    { "purpose": "project the review record onto the pull request", "operation_id": 92, "success": true }
  ],
  "chau7_handoff": [
    {
      "review_type": "security",
      "pull_request": 42,
      "workspace": "/repo/.aethyme/reviews/pr-42/security",
      "prompt": "Review pull request #42 (head `9f3c1a2b...`) for **security**. ..."
    }
  ]
}
```

This is the same seam `broker advanced deliveries dispatch` uses: the broker decides, the
caller performs the transport.

A failing GitHub write stops the tick. The rest of the plan describes a pull
request state that write was supposed to establish, so continuing past it would
publish a comment about labels that are not there.

The review that write was asking for goes back to `abandoned` before the tick
stops, and the next run asks for it again. That one line is load-bearing: the
unique index makes a row permanent for its head, so a row left at `requested`
after a failed `gh` call would be read as spend forever and that dimension would
never be reviewed on that commit. `abandoned` is the only state the router may
ask about again.

### Reading the ledger

The ledger is what answers "why was there no security review on #412", months
after anyone remembers the pull request:

```bash
aethyme broker advanced review ledger --repo owner/repo --pr 412
```

```
#412   security   satisfied  chau7            9f3c1a2b4d5e
#412   docs       recorded   record           9f3c1a2b4d5e
        no backend routes docs
#412   code       abandoned  provider_comment 9f3c1a2b4d5e
        quota_exhausted: You have exceeded your usage limit for the current billing period
```

It is read-only and needs no session. Drop `--pr` for the whole repository.
Each state means one thing and only one:

| State | Meaning | Asked again? |
| --- | --- | --- |
| `requested` | Recorded, nobody has picked it up | holds a slot |
| `running` | A reviewer is working on it | holds a slot |
| `satisfied` | A verdict landed | no |
| `failed` | Attempted, no verdict -- re-asking without a new head buys nothing | no |
| `recorded` | The policy performs nothing here; the row is the whole answer | no |
| `abandoned` | Nobody was ever asked, or a provider refused | **yes** |
| `waived` | A person excused this dimension at this head, on the record | no |

### When a provider refuses

`abandoned` covers two different situations that used to look identical: a
reviewer nobody ever reached, and a provider that was reached and said no. The
second one now says so.

When a review's GitHub write fails, the row's detail carries the provider's
answer -- classified, and then quoted:

```
quota_exhausted: You have exceeded your usage limit for the current billing period
```

The classification is one of `quota_exhausted`, `rate_limited`,
`provider_error` or `unknown`, and it answers the only question that matters in
the moment: whether waiting helps. `unknown` is an ordinary outcome rather than
a defect -- the refusal surface is scraped from prose no provider promises to
keep, so a message nobody has seen before still reaches you with the provider's
own words attached.

That is also why the words are kept *beside* the classification rather than
replaced by it. When the scrape misfires, you lose precision and never the
evidence.

Outstanding refusals surface without being asked for, because the operator who
needs them does not yet know which pull request to interrogate -- that is the
question:

```bash
aethyme broker status          # "2 refused reviews outstanding; 1 on exhausted
                               #  provider quota, which retrying does not clear"
aethyme broker status --json   # .review_refusals[]  and  .advice[]
```

A refusal drops off once a later request for the same dimension supersedes it:
the next push makes a new head, the router asks again, and the old refusal
becomes history rather than a current cause.

This states the cause; it does not clear the gate. The unblock is still a new
request against a provider that will answer, or [a scoped
waiver](#waiving-one-dimension).

### Closing a row

`review run` records and decides; it never learns how a review ended, because
the reviewer is a Chau7 tab or a provider bot rather than the broker. Whoever
performed it closes the row:

```bash
aethyme broker advanced review state --repo owner/repo --pr 412 \
    --type security --head 9f3c1a2b4d5e --state satisfied \
    --completed-for-commit 9f3c1a2b4d5e --verdict pass \
    --reviewer-provider github --reviewer-model reviewer-model \
    --note "no findings"
```

`--state satisfied` requires all three typed completion facts: the commit the
provider actually inspected, a normalized verdict (`pass`, `fail`,
`changes_requested`, or `commented`), and the provider identity. The optional
model is recorded when the provider exposes it; it is left unknown otherwise.
The request head and completion head are stored independently, so a late
result can be attached to the request it belongs to without claiming that
Aethyme asked for the commit the provider reported.

This is the other half of the `chau7_handoff` seam, and it is the intended way
a slot is released. `stale_after_minutes` is the backstop for when nothing
reports: it bounds how long a dead reviewer can hold a slot, but it costs a
duplicated review every time it fires, so an adapter that reports back is
strictly better than one that relies on it.

`--head <sha>` targets the request being reported, including a superseded one.
Without `--head`, an exact match for `--completed-for-commit` is used. If no
such row exists, the completion is accepted as an unsolicited provider result.
It creates a satisfied row with
`requested_at = null`, `requested_for_commit = null`, and `trigger =
unsolicited`, while retaining the completion commit, verdict, and reviewer
identity. A later request for that same commit fills in only the Aethyme-owned
request facts. A late result whose completion commit differs from its request
must name `--head`; an explicit head that names no request remains an error, so
a typo cannot create a result against an unrecorded request.

### Waiving one dimension

Sometimes a dimension will not clear and the change has to ship anyway: the
provider is out of quota, the reviewer is asleep, the fix is a one-line revert
of an outage. The tempting move is to close the row as `satisfied`, and it is
the wrong one -- that writes "a review happened" into the only record anybody
will ever consult:

```bash
aethyme broker advanced review waive --repo owner/repo --pr 412 \
    --type code --head 9f3c1a2b4d5e --reason "reverting the outage; reviewed offline"
```

`--head` is required and takes an abbreviation, resolved against the commits
this pull request has recorded. A dimension nobody ever requested has no
recorded commit to abbreviate from, so name the full forty characters there.
There is no default: the head *is* the waiver's scope, and defaulting it would
excuse a dimension at a commit nobody named.

The waiver is bound to four things together -- repository, pull request,
dimension, and head commit -- and that binding is the whole design:

- **One dimension.** Waiving `code` leaves `security` exactly as blocking as it
  was. There is no flag that waives everything, and there is nowhere to add one
  without changing the ledger's key.
- **One commit.** A new head has no waiver. It expires by construction, so
  nobody has to remember to withdraw it, and a waiver granted for a one-line
  revert cannot silently cover the rewrite that lands on top of it.
- **One person.** `--agent "<name> <email>"`, or `AETHYME_AGENT`. An
  unidentified operator is recorded as *an unidentified operator* rather than
  refused -- an anonymous waiver that admits it is anonymous is better evidence
  than a forged review, which is the alternative people actually reach for.
- **One reason, in words.** Every other `--reason` in the broker is kept only
  as a SHA-256 digest, because those exist to prove an authorization was given
  without retaining it. This one is stored as text, because it is addressed to
  whoever asks in March why this dimension is green.

The pull request comment shows `⊘ code — waived` with the author and reason
beside it, never a tick. `review ledger` shows `waived`, never `satisfied`.

Two refusals are deliberate. `review state --state waived` does not work: that
command takes no author and no reason, so accepting the label there would
reinstate the unattributed override this replaces. And a review already
`satisfied` cannot be waived, because that would overwrite the evidence of a
review that actually ran -- if a satisfied dimension is blocking something, the
problem is elsewhere.

## What this never does

- It never performs a GitHub write directly. Every projection action renders
  arguments for `aethyme broker advanced gh --session <id> --repo <owner/name> --reason
  "<authorization>" -- <gh-args>`, which is where authorization and
  coordination live.
- It never touches a label outside `label_prefix`, or a reserved one inside it.
- It never lets a commit trailer remove a review a rule required.
- It never waives more than the one dimension at the one head it was
  asked to waive, and never carries a waiver across a new head.
- It never falls back to a permissive default on a policy it cannot read. A
  `schema_version` newer than the broker understands is an error, because
  silently reviewing nothing is the one failure mode this must not have.
- It never merges, pushes, or edits a branch under review. The generated Chau7
  prompt says so explicitly, and the reviewer is started without the
  credentials that would let it.
- It never reviews a fork's pull request unless `include_forks = true`, and it
  says so in the decision rather than reporting nothing.
- It never starts a background poller. `review tick` is a bounded foreground
  pass; scheduling it is the operator's choice and the operator's cron.
- It never guesses who wrote a change. `authored_by_model` reads a declared
  `Model:` trailer and nothing else.

## See also

- [`pr-review-delivery.md`](pr-review-delivery.md) -- the durable watch and
  delivery lane for reviews that already exist on a pull request. That feature
  observes a pull request and notifies an adapter; this one decides whether a
  review is owed at all.
- [`broker-workflows.md`](broker-workflows.md) -- sessions, leases, gates, and
  the coordinated `gh` lane.
- [`../reference/cli.md`](../reference/cli.md) -- every broker command.
