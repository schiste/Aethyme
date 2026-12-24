//! The usage text.

use super::*;

pub const USAGE: &str = "\
aethyme collab — opt-in Local collaboration (experimental)

Disabled unless the repository's .aethyme/config.toml enables it:
  [collaboration]
  capture = \"advisory\"     # or \"required\"; \"off\" or absent = disabled
  project = \"proj-...\"     # from `aethyme collab enroll`
Under required capture any other [collaboration] setting is refused; under
advisory it is ignored with a warning. Only `broker submit` creates
collaboration state; until then every subcommand but status and enroll
refuses with not_initialized.
Every subcommand takes --json (one versioned object) and --repo <path>.
Nothing here runs in the background or contacts a service.

Usage:
  aethyme collab status [--json]
      Policy, state root, durability profile, schema, captures in flight or
      needing attention, reservations, unfinished reclamation and the
      required-capture fence. Works while disabled; never writes anything.
  aethyme collab enroll [--write] [--json]
      Mint a project ID and print the [collaboration] section that enables
      advisory capture. --write appends it to .aethyme/config.toml in the
      current worktree (refused in the main checkout while broker sessions
      exist) when neither that file nor the policy in force mentions
      collaboration; review and commit it.
  aethyme collab project enroll --commit <full-commit-oid> [--write] [--json]
      Propose a logical project descriptor anchored to an explicit committed snapshot.
      The proposal grants no local binding or authority until its pointer is committed.
  aethyme collab project bind --confirm <descriptor-record-id> [--json]
      Bind this local store to the exact descriptor and pointer committed in this clone.
      Binding grants no execution or acceptance authority.
  aethyme collab project association propose --peer-repo <path> [--write] [--json]
      Propose a bounded association between two independently approved local projects.
      The proposal grants no authority until its exact RecordId is confirmed locally.
  aethyme collab project association confirm --peer-repo <path> --confirm <record-id> [--json]
      Revalidate both committed descriptors and bindings, then persist confirmation only
      in the invoking project's local identity/object store.
  aethyme collab project association revoke --confirm <record-id> [--json]
      Revoke one exact local association record without accessing the peer store.
      A revoked RecordId stays revoked; a fresh proposal requires a new exact confirmation.
  aethyme collab contribution revise --operation ID [--brief-file PATH]
       [--file-operations PATH] [--depends-on RECORD_ID...] [--clear-dependencies] [--json]
      Append an immutable revision for one retained capture operation. A retry
      returns the same revision only when its normalized content matches; omitted
      file operations and dependencies inherit from the current head. A changed
      brief creates a new rationale revision.
      The optional file-operation document uses schema
      aethyme.collab-file-operations/experimental-v0 with lowercase-hex Git paths.
      Rename/copy entries require kind, from_hex and to_hex; split entries use
      kind, from_hex and a to_hex array. --clear-dependencies removes prior deps.
  aethyme collab capture recover [--json]
      Resolve captures a crashed process left in flight. Live ones are
      skipped; per-operation failures are reported and do not stop the rest.
  aethyme collab capture abort --operation <id> [--json]
      Abort an unfinished capture and release its reservation. A committed
      capture is refused: its source is released by reclamation.
  aethyme collab capture receipt --operation <id> [--json]
      Show a capture's receipt. `released` or `reclaimed` means the source is
      no longer promised; only `retained_local` is.
  aethyme collab capture release --operation <id> --confirm <receipt-record-id> [--json]
      Release only that committed capture's contribution root. Other roots may
      still retain source; this command does not reclaim or erase it.
  aethyme collab gc plan [--json]
      Survey retained data and record a plan. Removes nothing.
  aethyme collab gc apply --confirm <digest> [--json]
      Remove what that plan named and is still eligible; the rest is skipped
      with a reason. Refused while a capture, recovery or reader is active.
  aethyme collab gc resume [--json]
      Finish an interrupted apply, putting back anything now relied on.
  aethyme collab context --path <path> [--path <path>...] [--source <snapshot-id>]
                         [--analysis <envelope-file>...] [--max-items N]
                         [--revision-pin CONTRIBUTION@REVISION@sha256:HEX...]
                         [--max-brief-tokens N] [--max-matched-paths N] [--max-bytes N]
                         [--json]
      Retained contributions relevant to the paths, ranked, budgeted and
      explained. Briefs are untrusted data written by other agents. Without
      --source and a complete analysis covering every path, the answer is
      partial: an empty answer is not evidence that nothing relevant exists.
      --revision-pin selects exact immutable revisions; repeat it for each pin.
  aethyme collab brief attach (--contribution <record-id> | --operation <id>) <decision-file> [--json]
      Attach a decision brief (aethyme-brief-tokens/v0, at most 150 tokens) to
      a retained contribution. Bound contributions append an immutable revision;
      select --operation for a lineage shared by multiple logical contributions.

Additional explicit lifecycle commands (provisional Local packages):
  aethyme collab resolution prepare --request ID --object sha256:HEX
       --session-label LABEL --client-key KEY --limits PATH
       --target NAME --issuer NAME --wave ID --version N [--json]
      Charge one bounded attempt before exposing its exact metadata packet.
      Limits are a strict JSON file; labels are provenance, not authentication.
      Preparation and handoff intent require the exact current wave and target version.
      Repeating a client key returns status without a new charge or packet.
  aethyme collab resolution status --attempt TOKEN --session-label LABEL [--json]
      Read-only attempt status, including the retained limits and unknowns.
  aethyme collab resolution mark-dispatching --attempt TOKEN --session-label LABEL
       --target NAME --issuer NAME --wave ID --version N [--json]
      Record handoff intent before giving the packet to a local agent.
      This command records state only; it neither starts nor authorizes an agent.
  aethyme collab resolution mark-unknown --attempt TOKEN --session-label LABEL
       --detail PATH [--json]
      Record uncertainty using a UTF-8 detail file (at most 4096 bytes).
      The attempt stays charged; a late bound response may settle it.
  aethyme collab resolution packet --attempt TOKEN --session-label LABEL [--json]
      Recover an exported metadata packet without charging another attempt.
  aethyme collab resolution input --attempt TOKEN --session-label LABEL
       --snapshot sha256:HEX --path PATH [--json]
      Read one exact manifested input, with bytes encoded as lowercase hex.
  aethyme collab resolution import --attempt TOKEN --session-label LABEL
       --proposal PATH [--json]
      Import one strict attempt/request/manifest-bound response file. The
      result is retained and unverified; no dispatch, wave attachment or acceptance.
  aethyme collab resolution attach --attempt TOKEN --request ID --object sha256:HEX
       --target NAME --issuer NAME --wave ID --version N [--json]
      Attach a settled synthesis to its exact current wave for fresh verification.
      The result must cover every selected contribution. Grants no acceptance.
  aethyme collab authority status [--json]
      Read the native epoch/witness and ledger binding without changing state.
      Observation grants no authority; unbound, frozen and drift remain distinct.
  aethyme collab target status --target NAME [--json]
      Existing target revision, issuer, phase and version. Read-only.
  aethyme collab target propose --target NAME --issuer NAME --file PATH [--json]
      Strict regular-file TargetSpec, at most 256 KiB. Only valid explicit
      proposals may appoint a new target; no selection or dispatch follows.
  aethyme collab target select --target NAME --issuer NAME --revision ID [--json]
      Select an existing immutable revision. Active waves/budgets refuse.
  aethyme collab target hold --target NAME --issuer NAME --version N [--json]
      Hold an active phase waiting for operator input at the exact version.
  aethyme collab target resume --target NAME --issuer NAME --version N [--json]
      Resume the recorded held phase, without skipping checks.
  aethyme collab target native-gates list --target NAME --issuer NAME [--json]
      List up to 500 native-job retention records for the current target owner.
  aethyme collab target native-gates status --target NAME --issuer NAME --job ID [--json]
      Inspect native-job state and whether its roots remain retained.
  aethyme collab target native-gates release --target NAME --issuer NAME --job ID [--json]
      Abandon a prepared job or release completed-job roots. Dispatching and
      unknown jobs remain held because process-tree inactivity is unproven.
  aethyme collab target budget project --target NAME --issuer NAME --file PATH [--json]
      Appoint the immutable project budget policy from a strict bounded file.
  aethyme collab target budget objective --target NAME --issuer NAME --file PATH [--json]
      Appoint the immutable cap for the current target objective authorization.
  aethyme collab target budget status --target NAME --issuer NAME
       [--reservation ID | --nonce NONCE] [--json]
      Reconcile immutable policies, totals, and up to 500 newest reservation rows.
      Exact reservation or nonce lookup is included even when older than that
      page; nonce lookup is read-only and never retries or resumes work.
  aethyme collab target verifier prepare --harness-repo PATH --commit OID
       --inventory PATH --operation ID --docker ABSOLUTE_PATH --endpoint UNIX_SOCKET
       --file PLAN.json [--json]
      Retain the exact harness commit and canonical inventory, derive the runtime
      identity at the pinned Docker endpoint, and print the policy ID. This
      configures no producer and dispatches no work.
  aethyme collab target verifier configure --target NAME --issuer NAME
       --producer NAME --expected-generation none|N --file POLICY.json [--json]
      Appoint a producer by compare-and-swap after validating the retained roots.
  aethyme collab target verifier status --target NAME --issuer NAME --producer NAME [--json]
      Read appointment, authority, and selected-policy status; grants no dispatch.
  aethyme collab target verifier revoke --target NAME --issuer NAME
       --producer NAME --generation N [--json]
      Revoke exactly the observed producer generation.
  aethyme collab target capture-notice ingest --target NAME --issuer NAME
       --revision ID --alias ALIAS --operation ID [--json]
      Append an idempotent notice for an already retained selected contribution.
      The owner tick revalidates it before wave admission; notice receipt alone
      does not make the alias available.
  aethyme collab target capture-notice list --target NAME [--limit 1..512] [--json]
      Read notice outcomes for lost-response reconciliation.
  aethyme collab stop --epoch EPOCH --reason TEXT [--json]
      Freeze project ingress and rotate native authority. Running processes
      and external effects are not assumed cancelled; reconcile them.
  aethyme collab sensitive quarantine --incident ID --issuer LABEL --epoch FROZEN_EPOCH
                       --reason CODE --scope project [--json]
      Permanently block project-local retrieval after authority has been
      frozen. LABEL is audit text, not authentication.
  aethyme collab sensitive purge|resume --incident ID --confirm DIGEST [--json]
      Attempt or resume managed-store purge. Active/unknown work and readers
      keep the project quarantined; external copies remain explicit residuals.
  aethyme collab sensitive status --incident ID [--json]
      Show managed purge progress and unmanaged residual classes.
  aethyme collab export --target NAME --issuer NAME --source ID [--source ID...]
                       [--record ID@sha256:HEX...] --audience NAME --output PATH [--json]
      Closed source/advisory historical bundle. Exclusive private output;
      never overwrites, releases retained source or restores authority.
  aethyme collab handoff show --id ID [--json]
      Verify a retained request and display historical state/receipt IDs.
      Opens existing state (which may migrate it); grants no current agent guard.
  aethyme collab sync status [--json]
      Read local exchange bookkeeping, with no remote delivery/source promise.
  aethyme collab target run --target NAME --issuer NAME --appointment PATH
       --resources PATH --producer NAME --generation N --session N --remote NAME
       --destination refs/heads/NAME --docker ABSOLUTE_PATH --endpoint UNIX_SOCKET
       --timeout SECONDS
       --authorization TEXT --allow-replacement yes|no [--json]
      Explicit finite native controller appointment; existing target, budget,
      producer and pinned recipe required. Supports local bare Git only.
      A durable interrupted appointment requires reconciliation; no auto-replay.
  aethyme collab target run (without --appointment) / sync / handoff dispatch
      Refused with unsupported_profile. No state or argument file is read.
      These commands require their own appointed native adapters.
  aethyme collab target run status --target NAME --issuer NAME
       (--appointment ID | --nonce NONCE) [--json]
      Inspect one finite appointment after a lost response. Nonce lookup is
      bounded across revisions/epochs; dispatching is unknown and never replayed.

Exit codes: 0 done, 1 failed (I/O, database, Git, or an integrity failure
such as a corrupt object or receipt), 2 usage, 3 refused (disabled, policy,
location, or a state that forbids the action; do not retry unchanged).
";
