# Area notes: host resource leases

Last Updated: 2026-12-24

## A lapsed lease

A host lease that passes its expiry is quarantined and cannot be renewed, so
work that holds one must renew it on a clock that no slow step of that work can
starve.

Area: `aethyme-broker/src/resources.rs`, `resources/`.

- `renew` settles expired leases first, then requires the lease to be active.
- A quarantined lease is reclaimed on its own only when its holder process is
  gone; a recycled PID or a permission error counts as alive.
- Reclaim frees capacity. A lease that also holds ports or keys stays
  quarantined for an operator.
- On a busy database, `renew_unless_busy` tolerates the miss only while the
  lease is still unexpired.

Proof: `aethyme-broker/tests/` resource tests
`reap_reclaims_dead_capacity_and_explain_names_the_quarantined_holder`.

Detail: `resources.rs`, `resources/busy.rs`.
