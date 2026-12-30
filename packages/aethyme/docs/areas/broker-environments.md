# Area notes: environments

Last Updated: 2026-12-30

## Signalling processes

A recorded pid is not an identity, so stop or signal a component only after it is
observed `Alive` on pid, process group and start time; `Unproven` is reported,
never signalled.

Area: `aethyme-broker/src/environments/identity.rs`, `identity/` and
`drivers/process.rs`.

- Only `ESRCH` proves a process is absent. A permission error or a failed probe
  is not proof.

Proof: `environments/drivers_tests.rs` `an_unproven_identity_is_never_signalled`;
`environments/identity.rs`
`unavailable_or_ambiguous_process_probes_are_not_absence_proof`,
`only_esrch_is_process_absence_proof`.

Detail: `environments/identity/observation.rs`,
`environments/drivers/process.rs`.

## Finding a component's container

A container's name is no proof of ownership: start or remove a container found
by name only when all three `aethyme.*` labels name this environment and
component.

Area: `aethyme-broker/src/environments/drivers/container.rs` and
`drivers/container_lookup.rs`.

- A stopped container keeps its name and data, so waking or restarting starts
  it again instead of running a new one. It keeps the variables it was created
  with; destroy the environment to pass new ones.
- Destroy looks the container up even without a usable record. It asks no
  engine when there is neither a record nor the env file `start` writes first.

Proof: `tests/env_ops_cli/containers.rs`; on a real engine,
`environments/drivers_tests.rs` `container_conformance_when_an_engine_is_enabled`.

## Shared environments

A shared environment is owned by a ref, not a session: removing its declaration
on the default branch destroys it, and a declaration that cannot be read
destroys nothing, so keep a read failure an error.

Area: `aethyme-broker/src/environments/shared.rs`, `shared/declared.rs`,
`shared/sync.rs` and `shared/destroy.rs`.

- The supervisor destroys it once its declaration is gone from the default
  branch (removal on a feature branch does not count), and destroys and
  redeploys it when its declared profile changes.
- It also ends with `env shared destroy`, or `env down` / `env destroy` by id. A
  redeploy recreates it when the component set changes. The orphan sweep retries
  a failed destroy, and destroys one whose recorded directory is gone.
- `declared_file` returns `Ok(None)` only when the branch resolves and lists no
  such file; `sync_shared` destroys nothing on an error. `default_branch_file`
  drops the error, so do not decide a removal from it.

Proof: `environments/shared_tests.rs`
`only_removal_on_the_default_branch_destroys_it`,
`an_unreadable_declaration_destroys_nothing` (a file that does not parse);
`shared/declared/tests.rs`
`a_git_failure_is_an_error_not_an_absent_declaration`,
`only_a_file_absent_from_the_branch_reads_as_undeclared`.

Detail: `shared/declared.rs`, `shared/sync.rs`.
