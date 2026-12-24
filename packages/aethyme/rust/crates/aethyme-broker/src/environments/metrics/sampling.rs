//! Sampling one environment and recording samples.

use super::{
    ContainerStats, HISTORY_PER_PROFILE, ProcessRow, Sample, container_stats, engine_memory,
    process_table,
};
use crate::environments::drivers::ComponentIdentity;
use crate::environments::spec::Engine;
use std::collections::BTreeMap;

/// Measure one environment from its recorded component identities.
pub fn sample(
    identities: &[ComponentIdentity],
    table: &[ProcessRow],
    containers: &ContainerStats,
    at: i64,
) -> Sample {
    let mut bytes: Option<u64> = None;
    let mut cpu: Option<f64> = None;
    let mut methods: Vec<&str> = Vec::new();
    let mut unknown = false;
    for identity in identities {
        let measured = match identity {
            ComponentIdentity::Process(process) => {
                // The group leader must still be the process we started: a
                // reused pgid would measure an unrelated group.
                let leader_alive = table.iter().any(|r| r.pid == process.pid)
                    && crate::gates::process_start_time(process.pid)
                        .is_none_or(|start| start == process.start_time);
                let rows: Vec<&ProcessRow> =
                    table.iter().filter(|r| r.pgid == process.pgid).collect();
                if rows.is_empty() || !leader_alive {
                    None
                } else {
                    methods.push("ps_rss");
                    Some((
                        rows.iter().map(|r| r.rss_bytes).sum::<u64>(),
                        rows.iter().map(|r| r.cpu_pct).sum::<f64>(),
                    ))
                }
            }
            ComponentIdentity::Containers { ids, .. } => {
                let measured = engine_memory(containers, ids);
                if measured.is_some() {
                    methods.push("engine_stats");
                }
                measured
            }
            ComponentIdentity::None => continue,
        };
        match measured {
            Some((b, c)) => {
                bytes = Some(bytes.unwrap_or(0).saturating_add(b));
                cpu = Some(cpu.unwrap_or(0.0) + c);
            }
            None => unknown = true,
        }
    }
    methods.sort();
    methods.dedup();
    let method = if methods.is_empty() {
        "none".to_string()
    } else {
        methods.join("+")
    };
    Sample {
        // A component that runs but could not be measured makes the total
        // unknown, not smaller.
        bytes: if unknown { None } else { bytes },
        cpu_pct: if unknown { None } else { cpu },
        method,
        sampled_at: at,
    }
}

impl super::super::lifecycle::Lifecycle {
    /// Sample every active environment once, from one shared process-table
    /// snapshot. Returns how many were sampled.
    pub fn sample_active(
        &mut self,
        now: i64,
    ) -> Result<usize, super::super::lifecycle::LifecycleError> {
        let table = match process_table() {
            Ok(table) => table,
            Err(error) => {
                crate::warn_unrecorded("sample process memory", Err::<(), _>(error));
                Vec::new()
            }
        };
        let mut active = Vec::new();
        let mut containers: BTreeMap<Engine, Vec<String>> = BTreeMap::new();
        for record in self.store.list(None)? {
            if record.phase != super::super::store::EnvironmentPhase::Active {
                continue;
            }
            let mut identities = Vec::new();
            let mut unreadable = false;
            for value in self
                .store
                .components(&record.env_id)?
                .into_iter()
                .filter_map(|c| c.identity)
            {
                match serde_json::from_value::<ComponentIdentity>(value) {
                    Ok(identity) => {
                        if let ComponentIdentity::Containers { engine, ids, .. } = &identity {
                            containers.entry(*engine).or_default().extend(ids.clone());
                        }
                        identities.push(identity);
                    }
                    Err(_) => unreadable = true,
                }
            }
            active.push((record, identities, unreadable));
        }
        let mut stats = ContainerStats::new();
        for (engine, ids) in &containers {
            stats.extend(container_stats(*engine, ids));
        }
        let mut sampled = 0;
        for (record, identities, unreadable) in active {
            let mut measured = sample(&identities, &table, &stats, now);
            if unreadable {
                // A component we cannot identify makes the total unknown.
                measured.bytes = None;
                measured.cpu_pct = None;
            }
            self.store
                .record_sample(&record, &measured, HISTORY_PER_PROFILE)?;
            sampled += 1;
        }
        Ok(sampled)
    }
}
