# Repo Act lessons: Frozen validation runs and evidence

- Keep authoritative frozen plans, validation helpers, inputs and receipts on
  durable storage before execution; use temporary directories for scratch only.
  Before a long validation, choose a unique durable output directory outside
  frozen input or proposal bundles and preflight that its parent can accept
  output with an exclusive-create canary that is then removed. Refuse before
  expensive work if the preflight fails; never chmod or unfreeze prior evidence
  to make it writable. After a reboot, mark missing evidence interrupted or
  unavailable. Recorded hashes do not recover missing bytes or recreate a trust
  record. Before expensive runs, preflight serialization of the complete final
  source and provenance snapshot against receipt limits; place large inventories
  in bounded, hashed sidecars.
- Preserve the complete outer `broker advanced resources run <request> -- ...`
  invocation for supervised native checks, bound to the frozen resource request.
  The helper must refuse before resource probes or Cargo when the host lease ID
  or generation is absent or malformed, and record both
  in its result. A local Cargo lock and headroom monitor do not prove host
  admission. Exercise the missing-lease refusal without starting Cargo.
- Before an expensive run, invoke the exact frozen helper entrypoint in its
  plan and offline-control modes. Require nonempty parsed output with the
  expected identity, schedule and zero-Cargo result; exit zero alone can hide a
  missing entrypoint. Bind redundant manifest fields to the same final bytes.
- Before sealing a validation packet, require every input referenced by its
  plan, argv, or README to exist and match its pinned hash; hashing only the
  files that happen to be present can silently bless an incomplete packet.
  Recheck every required path after copying the packet to durable storage.
  Before freezing execution argv, check it against the actual helper parser
  and environment allowlist; do not pass defaults already fixed by the runner as
  caller overrides. Successful plan or intent generation alone does not prove
  that execution accepts the same argv.
- Give each validation attempt, including failed setup and guard-removal runs,
  unique log and manifest paths. Check which filenames the delegated monitor
  owns; store caller summaries under distinct names instead of overwriting or
  exclusively creating those monitor outputs. Preserve earlier outputs before retrying.
  If the helper exclusively creates its output root, preflight its parent with a
  removable canary and leave the output root absent; do not precreate it.
  Freeze source for each invocation and record the exact head and dirty-state
  hashes before and after it. If relevant source changes during a run, retain
  that run as diagnostic evidence and rerun the committed source.
- Treat frozen source and review artifacts as immutable. When source changes
  after an artifact is bound to a published hash, keep the earlier artifact
  intact and create a new version bound to the new exact hashes.
