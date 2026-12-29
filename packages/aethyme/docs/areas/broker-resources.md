# Area notes: host resource leases

Last Updated: 2026-12-29

## A lapsed lease

A host lease that passes its expiry is quarantined and cannot be renewed, so
work that holds one must renew it on a clock that no slow step of that work can
starve.

Area: `aethyme-broker/src/resources.rs`, `resources/busy.rs`.

- `renew` settles expired leases first, then requires the lease to be active.
- A quarantined lease is reclaimed on its own only when its holder process is
  gone; a recycled PID or a permission error counts as alive.
- Reclaim frees capacity. A lease that also holds ports or keys stays
  quarantined, with one exception: preparation releases a dead holder's lease
  that holds only the preparation cache.
- On a busy database, `renew_unless_busy` tolerates the miss only while the
  lease is still unexpired.

Proof: for quarantine, `resources.rs`
`expiry_quarantines_until_generation_confirmed_reconciliation`; for the busy
case, `resources/busy.rs`
`a_renewal_lost_to_a_lock_is_an_error_only_after_the_lease_expired`. No test
asserts that an expired lease cannot be renewed; read `renew`.

Detail: `resources.rs`, `preparation.rs` `reclaim_dead_cache_holders`.

## Builds and tests while memory is short

On macOS and Linux, an agent's test or build is refused below 10% of available
memory, and below 20% the agent is told to queue it.

Area: `aethyme-broker/src/memory_guard/`, `resources/memory_admission.rs`.

- Queue heavy work with
  `aethyme broker advanced resources run --units <n> --wait 30m -- <command>`.
  Without `--wait` it fails at once when the pool is full.
- The hook recognises common test and build commands by name. Queued commands
  and scripts with neutral names pass.
- A pool that follows memory halves its limit below 30% and drops it to one
  unit below 20%. When nobody holds it, it still admits one request of any
  allowed size; below 5% it admits nothing. The kernel's own pressure level can
  lower the limit further, never raise it.
- On macOS one watcher per computer pauses large processes that agents started,
  after two consecutive readings below 10% or one below 5%. It spares the
  longest-running one unless that holds over half of the memory. It continues
  them one at a time and kills nothing.
- On macOS, paced unattended cleanup starts no deletion below 20%. The checkout
  trash deleter paces itself and goes on.
- `AETHYME_MEMORY_GUARD=off` in the hook's environment turns off its advice, its
  refusal and its start of the watcher. It changes neither the pool limits nor a
  watcher that already runs.

Proof: `memory_guard/tests.rs`
`heavy_commands_are_refused_only_while_memory_is_short` and
`a_single_short_reading_pauses_nothing_and_a_second_does`; `resources.rs`
`memory_pressure_shrinks_admission_of_a_pool_that_follows_it` and
`exhausted_memory_starts_nothing_until_some_is_back`.
Detail: `aethyme broker advanced resources memory` shows what is paused.
