# Area notes: host resource leases

Last Updated: 2026-12-24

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
