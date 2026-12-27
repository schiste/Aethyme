//! Removing superseded host gate caches.

use super::*;

/// While gate caches are placed on a storage root, remove the host cache's
/// gate caches: each under its exclusive lease (a gate still running on one
/// keeps it), paced, until `deadline`. Never moved: a cache is rebuilt.
pub fn evict_superseded_host_gate_caches(
    ledger: &mut Ledger,
    registry: &Path,
    deadline: Instant,
    pace: Duration,
    alive: &mut dyn FnMut() -> bool,
    report: &mut PlacementReport,
) {
    let _span = crate::phase_telemetry::span("storage_placement_host_gate_cache_evict");
    let leases = evict::leased_gate_caches(registry);
    let now = super::super::now_ms();
    let candidates: Vec<Candidate> = ledger
        .items
        .iter()
        .filter(|item| item.root_kind == RootKind::HostCache && item.class == Class::GateCache)
        .flat_map(|item: &Item| {
            item.children
                .iter()
                .map(|child| evict::child_candidate(item, child, Reason::Expired))
                .collect::<Vec<_>>()
        })
        .collect();
    for candidate in candidates {
        if Instant::now() >= deadline || !alive() {
            break;
        }
        if let Some(why) = evict::refuse(&candidate, leases.as_ref(), now) {
            crate::phase_telemetry::add("storage_placement_host_gate_cache_kept", Duration::ZERO);
            report.reason(&candidate.label(), &why);
            continue;
        }
        let mut beat = || {
            alive();
        };
        match evict::remove_protected(&candidate, registry, &mut beat, None) {
            Ok(_) => {
                crate::phase_telemetry::add(
                    "storage_placement_host_gate_cache_evicted",
                    Duration::ZERO,
                );
                report.host_gate_caches_evicted += 1;
                report.host_gate_cache_bytes_evicted += candidate.bytes;
                super::super::check::forget(ledger, &candidate);
            }
            Err(why) => {
                crate::phase_telemetry::add(
                    "storage_placement_host_gate_cache_kept",
                    Duration::ZERO,
                );
                report.reason(&candidate.label(), &why);
            }
        }
        if !pace.is_zero() {
            std::thread::sleep(pace);
        }
    }
}
