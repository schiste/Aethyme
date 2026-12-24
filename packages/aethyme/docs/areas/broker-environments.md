# Area notes: environments

Last Updated: 2026-12-24

## Signalling processes

A recorded pid is not an identity, so stop or signal a component only after it is
observed `Alive` on pid, process group and start time; `Unproven` is reported,
never signalled.

Area: `aethyme-broker/src/environments/`.

- Only `ESRCH` proves a process is absent. A permission error or a failed probe
  is not proof.

Proof: `environments/drivers_tests.rs` `an_unproven_identity_is_never_signalled`;
`environments/identity.rs`
`unavailable_or_ambiguous_process_probes_are_not_absence_proof`,
`only_esrch_is_process_absence_proof`.

Detail: `environments/identity.rs`, `environments/drivers.rs`.

## Shared environments

A shared environment is owned by a ref, not a session: removing its declaration
on the default branch destroys it, and a declaration that cannot be read is
meant to destroy nothing.

Area: `aethyme-broker/src/environments/shared.rs`.

- Removal on a feature branch does not count.
- It also ends with `env shared destroy`, or `env down` / `env destroy` by id. A
  redeploy recreates it when the component set changes. The orphan sweep retries
  a failed destroy, and destroys one whose recorded directory is gone.
- Exception today (a bug): `declared_file` reads any failure of
  `git cat-file -e` as "no such file", and `sync_shared` then treats every
  shared entry as removed. Do not copy that pattern.

Proof: `environments/shared_tests.rs`
`only_removal_on_the_default_branch_destroys_it`,
`an_unreadable_declaration_destroys_nothing` (one kind of unreadable; not the
`cat-file` path).

Detail: `environments/shared.rs` `declared_file`, `sync_shared`.
