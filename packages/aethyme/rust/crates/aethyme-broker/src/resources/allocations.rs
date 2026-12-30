//! Planning the allocations of a request.

use super::*;

pub(super) fn plan_allocations(
    request: &HostResourceRequest,
    occupied: &[Occupied],
    memory: MemoryAdmission,
) -> Result<(Vec<HostResourceAllocation>, Vec<HostResourceConflict>), HostResourceError> {
    #[derive(Clone, Copy)]
    struct CapacityBundle {
        limit: u32,
        requested_units: u128,
        conflicting_limits: bool,
        /// Any requirement of this bundle on the pool follows memory pressure.
        follows_memory: bool,
    }

    let mut capacity_bundles = BTreeMap::<String, CapacityBundle>::new();
    for requirement in &request.resources {
        if let HostResourceKind::Capacity {
            pool,
            units,
            limit,
            pressure,
        } = &requirement.resource
        {
            let bundle = capacity_bundles
                .entry(pool.clone())
                .or_insert(CapacityBundle {
                    limit: *limit,
                    requested_units: 0,
                    conflicting_limits: false,
                    follows_memory: false,
                });
            bundle.conflicting_limits |= bundle.limit != *limit;
            bundle.follows_memory |= *pressure == Some(CapacityPressure::Memory);
            bundle.requested_units = bundle.requested_units.saturating_add(u128::from(*units));
        }
    }

    let mut proposed = Vec::new();
    let mut conflicts = Vec::new();
    let mut checked_capacity_pools = BTreeSet::new();
    let mut rejected_capacity_pools = BTreeSet::new();
    let seed = &request_digest(request)?[..12];
    for requirement in &request.resources {
        match &requirement.resource {
            HostResourceKind::Namespace { prefix } => proposed.push(allocation(
                &requirement.key,
                "namespace",
                format!("{}-{seed}", sanitize(prefix)),
                None,
                None,
            )),
            HostResourceKind::TcpPort { start, end } => {
                // Nothing holds a port between iterations, so a port this
                // bundle already chose still binds: exclude it explicitly, or
                // every request over an overlapping range gets the same one
                // (#1235).
                let port = (*start..=*end).find(|p| {
                    let value = p.to_string();
                    !occupied
                        .iter()
                        .any(|o| o.kind == "tcp_port" && o.value == value)
                        && !proposed.iter().any(|a: &HostResourceAllocation| {
                            a.kind == "tcp_port" && a.value == value
                        })
                        && TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, *p)).is_ok()
                });
                if let Some(port) = port {
                    proposed.push(allocation(
                        &requirement.key,
                        "tcp_port",
                        port.to_string(),
                        None,
                        None,
                    ));
                } else {
                    conflicts.push(conflict(
                        "resource_contention",
                        &requirement.key,
                        "tcp_port",
                        format!("{start}-{end}"),
                        "no broker-free and OS-bindable port remains",
                        None,
                    ));
                }
            }
            HostResourceKind::Capacity {
                pool, units, limit, ..
            } => {
                if checked_capacity_pools.insert(pool.clone()) {
                    let bundle = capacity_bundles.get(pool).ok_or_else(|| {
                        HostResourceError::InvalidRequest("capacity pool summary is missing".into())
                    })?;
                    let matching = occupied
                        .iter()
                        .filter(|o| o.kind == "capacity" && o.value == *pool)
                        .collect::<Vec<_>>();
                    let mut rejected = false;
                    if bundle.conflicting_limits {
                        conflicts.push(conflict(
                            "capacity_policy_mismatch",
                            &requirement.key,
                            "capacity",
                            format!(
                                "{pool}:{} units with conflicting limits",
                                bundle.requested_units
                            ),
                            "the request bundle declares different limits for this capacity pool",
                            None,
                        ));
                        rejected = true;
                    }
                    if let Some(owner) = matching.iter().find(|o| o.limit != Some(bundle.limit)) {
                        conflicts.push(conflict(
                            "capacity_policy_mismatch",
                            &requirement.key,
                            "capacity",
                            format!("{pool}:{}/{limit}", bundle.requested_units),
                            "active pool uses a different limit",
                            Some(owner.lease_id.clone()),
                        ));
                        rejected = true;
                    }
                    if !rejected {
                        let used = matching
                            .iter()
                            .filter_map(|o| o.units)
                            .fold(0u128, |total, units| {
                                total.saturating_add(u128::from(units))
                            });
                        let stranded = matching
                            .iter()
                            .filter(|o| o.quarantined && o.holder_pid.is_none_or(|_| o.holder_gone))
                            .collect::<Vec<_>>();
                        let stranded_units = stranded
                            .iter()
                            .filter_map(|o| o.units)
                            .fold(0u128, |total, units| {
                                total.saturating_add(u128::from(units))
                            });
                        // No release by a live holder can make room: only an
                        // operator's reconcile frees these units, so polling
                        // for them would only spend the caller's whole budget.
                        if let Some(first) = stranded.first()
                            && stranded_units.saturating_add(bundle.requested_units)
                                > u128::from(bundle.limit)
                        {
                            conflicts.push(conflict(
                                ORPHANED_HOLDER_CONFLICT_CODE,
                                &requirement.key,
                                "capacity",
                                format!("{pool}:{}/{limit}", bundle.requested_units),
                                &format!(
                                    "{stranded_units}/{limit} units are held by quarantined lease(s) with no live holder, so this request for {} cannot fit until they are reconciled; waiting cannot release them, review cleanup and run aethyme broker advanced resources reconcile {} --confirm {}",
                                    bundle.requested_units, first.lease_id, first.generation
                                ),
                                Some(first.lease_id.clone()),
                            ));
                            rejected = true;
                        } else if bundle.follows_memory
                            && (used > 0 || memory == MemoryAdmission::Exhausted)
                            && used.saturating_add(bundle.requested_units)
                                <= u128::from(bundle.limit)
                            && used.saturating_add(bundle.requested_units)
                                > u128::from(admitted_units(bundle.limit, memory, pool))
                        {
                            // Fits the declared limit, not the one this
                            // pressure allows. Ordinary contention: a holder
                            // finishing or the pressure easing both make room,
                            // and the wait loop re-plans on its bounded tick.
                            let admitted = admitted_units(bundle.limit, memory, pool);
                            let outside = match unqueued_units(pool) {
                                0 => String::new(),
                                units => format!(
                                    " and commands outside the queue use the memory of {units} unit(s)"
                                ),
                            };
                            conflicts.push(conflict(
                                "resource_contention",
                                &requirement.key,
                                "capacity",
                                format!("{pool}:{}/{limit}", bundle.requested_units),
                                &format!(
                                    "host memory pressure is {}{outside}, so this pool admits {admitted}/{limit} units; {used} are in use by {} running build/cache slot holder(s) and this bundle requests {} units",
                                    memory.as_str(),
                                    matching.len(),
                                    bundle.requested_units
                                ),
                                matching.first().map(|o| o.lease_id.clone()),
                            ));
                            rejected = true;
                        } else if used.saturating_add(bundle.requested_units)
                            > u128::from(bundle.limit)
                        {
                            conflicts.push(conflict(
                                "resource_contention",
                                &requirement.key,
                                "capacity",
                                format!("{pool}:{}/{limit}", bundle.requested_units),
                                &format!(
                                    "pool has {used}/{limit} units in use by {} running build/cache slot holder(s); this bundle requests {} units",
                                    matching.len(), bundle.requested_units
                                ),
                                matching.first().map(|o| o.lease_id.clone()),
                            ));
                            rejected = true;
                        }
                    }
                    if rejected {
                        rejected_capacity_pools.insert(pool.clone());
                    }
                }
                if rejected_capacity_pools.contains(pool) {
                    continue;
                }
                proposed.push(allocation(
                    &requirement.key,
                    "capacity",
                    pool.clone(),
                    Some(*units),
                    Some(*limit),
                ));
            }
            HostResourceKind::ExclusiveKey { name } => {
                if let Some(owner) = occupied
                    .iter()
                    .find(|o| o.kind == "exclusive_key" && o.value == *name)
                {
                    let reason = format!("exclusive key is held by lease {}", owner.lease_id);
                    conflicts.push(conflict(
                        "resource_contention",
                        &requirement.key,
                        "exclusive_key",
                        name.clone(),
                        &reason,
                        Some(owner.lease_id.clone()),
                    ));
                } else {
                    proposed.push(allocation(
                        &requirement.key,
                        "exclusive_key",
                        name.clone(),
                        None,
                        None,
                    ));
                }
            }
        }
    }
    mark_orphaned_holder_conflicts(&mut conflicts, occupied);
    Ok((proposed, conflicts))
}
