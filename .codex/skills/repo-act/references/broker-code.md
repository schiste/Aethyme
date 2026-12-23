# Repo Act lessons: Broker and engine code: deadlines, locks, persisted data, processes

- For graph-backed fast paths, distinguish file parsing coverage from relationship
  resolution. Inspect per-language use evidence and unresolved calls and imports;
  missing or unresolved evidence cannot prove disjointness. Observed counts alone
  do not certify relationship completeness.
- For commands protected by repository-relative artifact claims, verify that
  the named session owns the checkout and the generator runs at its root. Test
  nested-directory and wrong-worktree refusals before dispatch; a normalized
  resource key alone cannot align a child command's relative output paths.
- Before moving broker Git reads to worker threads, trace thread-local Git
  deadlines, environment isolation and timeout reporting. Preserve these
  safeguards and their caller-visible effects across threads; otherwise retain
  sequential execution and optimize another part of the path.
- When combining Git identity queries, preserve checkout-context checks.
  `--git-common-dir` succeeds in bare repositories too; require an explicit
  true `--is-inside-work-tree` result when checkout evidence is needed. Compare
  main, nested and linked worktrees, and test bare and unavailable contexts
  before removing a separate discovery call.
- In nonblocking readiness readers, distinguish available bytes from
  `WouldBlock`: wait only after `WouldBlock`, and drain buffered input without
  a polling sleep after every byte. Assert injected wait-callback counts for
  buffered reads, retries and expired deadlines; measure elapsed gains with a
  rebuilt pair in a separate uninstrumented Playground run.
- For bounded searches that stop on success, charge the base work and actual
  batches rather than rejecting the complete hypothetical search window.
  Exercise an early exact match whose full window exceeds the budget, and a
  partially searched window that exhausts it. Exhaustion must remain unknown,
  never a negative or a successful cleanup proof; keep independent type/mode
  checks and advance any cached search-profile version when behavior changes.
- For deadline-bounded cleanup, separate candidate discovery from the
  assertion that partial work completed. One short wall-clock budget may expire
  during discovery. Use a deterministic deadline seam to prove partial progress
  and a seeded persisted marker to test fresh-process resume; assert the marker
  before invoking the resume path.
- In a deadline-bounded loop, recheck the monotonic deadline after every
  callback or heartbeat and before accepting a result. That work can consume the
  remaining budget even when the loop checked immediately beforehand; test this
  with an injected callback that runs past the deadline.
- Before adding broker-owned persistent sidecars, verify each generated path
  matches `runtime_paths.rs` and the standard runtime `.gitignore` prefix. Add
  a regression from the path producer to the runtime-path classifier; keep
  private-file checks strict if an ignore mismatch is found.
- For changed-path tree comparisons, pass each path as a separate argument; use
  NUL-delimited transport when paths need to cross a file boundary. A newline-
  joined list passed as one quoted pathspec can silently match no files. Retain
  the executed argv, exit status, stdout and stderr, and require a positive
  control that detects a known changed path before treating empty diff output
  as equality.
- When bounding subprocess output, audit every consumer for parsing or evidence
  use. Keep draining after the cap, expose an explicit truncation signal, and
  refuse to treat a valid-looking prefix as a complete listing or proof.
  Preserve the provider exit status and test both the cap boundary and a
  syntactically valid truncated prefix. For command-specific field protocols,
  capture one bounded sample from the exact argv and test its real framing and
  context fields alongside malformed and truncated fixtures.
- Before mutating source or spawning children, freeze and verify the complete
  helper closure against its pins and preflight required process-control
  capabilities in the actual interpreter at every spawn entrypoint. For owned
  groups, retain the leader unreaped through bounded TERM/KILL cleanup, probe
  non-zombie members, reap once, then probe final group absence; never signal
  the group after reaping. A TERM/KILL error can be discharged only after the
  leader is reaped and a successful final probe proves group absence; EPERM
  itself never proves absence. Refuse when ownership or capabilities are unknown.
  Test early leader exits with open and closed pipes, setup and monitoring
  exceptions, and finite deadlines for every synthetic process. Original group
  absence proves only that group's absence; it says nothing about escaped or
  detached descendants.
- When verifying mutable file inputs, open with no-follow and nonblocking flags
  before checking the descriptor is a regular file. A path replaced with a FIFO
  can block an ordinary read-only open before the type check. Verify bounded,
  stable bytes through that same descriptor; include a finite FIFO refusal
  control that cannot start the expensive work.
- Recheck a long-lived controller's compatibility after acquiring a mutation
  lock; an open-time check can go stale during the wait. State the transition
  protocol separately: this check does not serialize migrations or protect
  clients that predate it. Exercise the real mutation entrypoint with a
  deterministic floor change at the lock boundary and assert data preservation.
- Before adding strict validation or recovery for persisted data, inspect every
  production writer and test its exact serialized bytes. Accept only known
  producer encodings, and bind the exact observed bytes across plan/apply when
  an operator confirmation spans invocations; test re-encoding drift and
  rollback after the write-side recheck.
- For recovery code that returns private control material, distinguish request
  identity from caller authority. Keep recovery internal until a durable journal
  and recovery lock bind ownership; public inventory must not confer token
  recovery authority. Read grant identity, state, allocations and retaining holds
  from one database snapshot.
- For bounded persistent writers, bound scratch-file count across repeated
  interruptions as well as each file's bytes. Exercise the real publication
  boundary, preserve the previous record, and verify safe resume and writer
  contention. Prefer serialized fixed scratch ownership over accumulating names;
  never recover by deleting unrelated files matching a prefix.
