# Area notes: gates

Last Updated: 2026-12-24

## Cached verdicts

A gate whose verdict depends on something other than the tree, such as commit
messages, must set `cache = false`, or an earlier result for the same tree,
definition and execution profile is served again.

Area: `aethyme-broker/src/gates.rs`, `store/queue/gate_cache.rs`,
`.aethyme/gates.toml`.

- Only a pass, or a failure classed `test_failure`, is reused. Infrastructure
  errors and timeouts run again.
- Clearing a result hides the rows recorded before the clear.

Proof: `aethyme-broker/tests/gates_e2e.rs` `selection_run_cache_and_fail_fast`,
`cache_false_gate_reruns_for_the_same_tree`,
`environment_and_timeout_failures_are_classified_and_not_cached`.

Detail: `store/queue/gate_cache.rs`
`cached_gate_result_for_execution_profile`.

## What trust covers

The trust digest covers gate definitions and preparation commands, so a policy
not approved before stops gates and submit until it is approved; a new field
that changes execution must enter that digest.

Area: `aethyme-broker/src/broker/gate_trust.rs`, `gates.rs`, `preparation.rs`.

- A gate is digested by name and `definition_hash`; put a new execution field
  into that hash.
- Approval (`aethyme broker advanced trust`) refuses without a terminal. An
  environment switch bypasses that for the test suite; do not use it.
- A repository with earlier gate history is trusted once with its current
  policy and the event is recorded.
- `environments.toml` commands are not part of this digest.

Proof: `aethyme-broker/tests/gate_trust_cli.rs`
`a_landed_gate_change_refuses_the_next_submit_until_trusted_again`,
`trust_refuses_without_a_terminal`.

Detail: the module comment of `gate_trust.rs`.
