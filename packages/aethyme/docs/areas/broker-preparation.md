# Area notes: dependency preparation

Last Updated: 2026-12-24

## Keeping the lease

Do not rely on a step's heartbeat to keep a preparation's cache lease alive:
census, free-space checks and record writes run between steps and can outlast
the lease, so a separate keeper thread renews it.

Area: `aethyme-broker/src/preparation.rs`,
`preparation_lease_keeper.rs`, `preparation_outcome_recovery.rs`.

- The keeper owns its database connection. It leaves a released or quarantined
  lease alone.
- A running step's heartbeat requires 2 GiB on the volumes the install writes
  and 256 MiB on broker state, not the build reserve, which is checked before
  a step starts.

Proof: `preparation.rs`
`the_cache_lease_is_renewed_while_the_preparing_thread_is_busy_between_steps`.

Detail: the module comment of `preparation_lease_keeper.rs`.

## The install cap

The install pool refuses a request whose limit differs from an active holder's,
so a preparation must adopt the active limit; a new configured value waits until
the pool drains.

Area: `aethyme-broker/src/preparation_install_cap.rs`.

- The configured value is `[installs] max_concurrent` in the host state's
  `preparation.toml`; without one a default comes from CPUs and memory.
- The short lane is tried, never waited for.

Proof: `preparation_install_cap.rs`
`the_active_pool_limit_always_wins_and_a_default_is_persisted_and_reused`
(the choice of limit; not the coordinator's refusal).

Detail: `preparation_install_cap.rs`, `preparation_install_lane.rs`.

## Sharing prepared outputs

The output-sharing pass must substitute files only by copy-on-write clone, never
by hard link: a later write in one checkout would otherwise reach the pool and
other checkouts.

Area: `aethyme-broker/src/preparation_output_share.rs`.

- Files that already have several links are left alone.
- Where the volume cannot clone, the pass changes nothing and says why.
- Package-store import is a different path and may hard link where the manager
  supports it (`preparation_package_store.rs`).

Proof: `preparation_output_share.rs`
`identical_large_files_are_shared_through_the_pool` (returns early on a volume
that cannot clone), `only_a_cloning_volume_shares_outputs`; for files with
several links, `hard_linked_files_and_a_lost_lease_are_left_alone`.

Detail: the module comment of `preparation_output_share.rs`.
