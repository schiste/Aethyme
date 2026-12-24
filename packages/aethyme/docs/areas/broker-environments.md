# Area notes: environments

Last Updated: 2026-12-24

## Signalling processes

A recorded pid is not an identity, so stop or signal a component only after it is
observed `Alive` on pid, process group and start time; `Unproven` is reported,
never signalled.

Area: `aethyme-broker/src/environments/`.

- Only `ESRCH` proves a process is absent. A permission error or a failed probe
  is not proof.

Proof: `environments/identity.rs`
`unavailable_or_ambiguous_process_probes_are_not_absence_proof`,
`only_esrch_is_process_absence_proof`.

Detail: `environments/identity.rs`, `environments/drivers.rs`.

## Shared environments

A shared environment is destroyed by `env shared destroy` or by removal of its
declaration on the default branch; a declaration that cannot be read must
destroy nothing, so never treat a read error as "not declared".

Area: `aethyme-broker/src/environments/shared.rs`.

- Removal on a feature branch does not count, and session cleanup leaves shared
  environments alone.
- Use `declared_file`, which keeps a read failure as an error.

Proof: `environments/shared_tests.rs`
`only_removal_on_the_default_branch_destroys_it`,
`an_unreadable_declaration_destroys_nothing`.

Detail: the module comment of `environments/shared.rs`.
