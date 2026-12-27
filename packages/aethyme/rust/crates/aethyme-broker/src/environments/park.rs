//! Park and wake (#1212).
//!
//! An environment holds two leases: a reservation (namespace, ports) for its
//! whole life and a capacity lease only while it runs. Parking stops every
//! component, proves it stopped, then releases the capacity lease; waking
//! acquires capacity first (waiting up to `--wait`, or failing clearly) and
//! only then starts components. No lease ever holds a partial allocation and
//! `HostLeaseState` is unchanged.
//!
//! A wake whose start or health check fails stops what it started, releases
//! capacity and returns to `parked` when every stop succeeds. If rollback
//! cannot prove a component stopped, its identity and capacity stay recorded
//! in `quarantined` so `down` can retry safely. A wake that gets no capacity
//! within `--wait` stays `parked` with `capacity_timeout` and starts nothing.
//! A park whose stop cannot be proven also goes to `quarantined` and keeps
//! its capacity.
//!
//! **Restart (#1294).** `restart` stops one component, or every running one
//! in reverse start order, and starts them again in start order, under the
//! environment's operation lock and without touching capacity or the
//! reservation: the same ports, namespace and provisioned data, and every
//! other component keeps running. Each restarted component's health is
//! re-checked. Only an active environment restarts (`not_active`). A stop
//! that cannot be proven quarantines the environment as park does; a
//! component that fails to start or become healthy leaves the environment
//! active with `last_error` naming it, its process (if any) still recorded
//! so `down` stops it.
//!
//! Ports stay reserved while parked, but only Aethyme respects the
//! reservation: another process may bind one in the meantime. A wake checks
//! first and fails with `port_in_use`, naming the port, rather than starting
//! a component that would answer on a different port than its routes.

use crate::managed_services::ManagedServicePhase;

mod bindings;
mod parking;
mod restart;
mod wake;
mod wake_locked;

const SETTLE: [ManagedServicePhase; 3] = [
    ManagedServicePhase::RemovalPending,
    ManagedServicePhase::Removed,
    ManagedServicePhase::Settled,
];
