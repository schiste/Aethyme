//! Listing the archives and what does not belong among them.

use super::*;

/// One line per recovery archive the ledger knows, with a live landed check.
pub fn archives_value(host_state: &Path) -> Value {
    let ledger = Ledger::load(host_state);
    let (budgets, _) = Budgets::load(host_state);
    // Live answers: every default tip is read afresh for this listing.
    super::super::landing::shared().expire_tips();
    let mut rows = Vec::new();
    let mut foreign = ForeignEntries::default();
    for item in ledger
        .items
        .iter()
        .filter(|item| item.class == Class::RecoveryArchives)
    {
        foreign.add(&item.path());
        for child in item
            .children
            .iter()
            .filter(|child| !super::super::is_partial_archive_name(&child.name))
        {
            let path = item.path().join(&child.name);
            // A ledger written before foreign entries were told apart may
            // still list one: judged afresh, never listed as an archive.
            if !super::super::is_archive_shaped(&path, &child.name) {
                continue;
            }
            let (landed, holds) = super::super::evict::archive_landing_and_holds(&path);
            let kept = super::super::keep_marker(&path).exists();
            let notice = ledger.archive_notices.get(&child.name);
            let mut probe = child.clone();
            probe.kept = kept;
            rows.push(json!({
                "id": child.name,
                "session_id": child.session_id,
                "bytes": child.bytes,
                "landed": landed.is_ok(),
                "not_landed_because": landed.err(),
                "holds": holds,
                "created_ms": child.created_ms,
                "expires_ms": super::super::archive_expiry(&probe, &budgets),
                "noticed_at_ms": notice.map(|notice| notice.noticed_at_ms),
                "kept": kept,
            }));
        }
    }
    let staging: Vec<Value> = super::super::unfinished_archive_staging(host_state)
        .into_iter()
        .map(|(path, bytes)| json!({"path": path.to_string_lossy(), "bytes": bytes}))
        .collect();
    json!({
        "schema": "aethyme.storage-archives/v1",
        "unlanded_archive_days": budgets.unlanded_archive_days,
        "archives": rows,
        "unfinished_staging": staging,
        "foreign_entries": foreign.value(),
    })
}

/// How long [`archives_value`] spends measuring foreign entries in all.
const FOREIGN_MEASURE_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

/// How many foreign entries [`archives_value`] names; the rest are counted.
const FOREIGN_NAMED: usize = 20;

/// Entries under the recovery-archive directories not recognised as
/// archives (stray files, old deploy rollout backups): counted and measured
/// apart, never listed as archives; inspect before removing.
#[derive(Default)]
struct ForeignEntries {
    pub(super) names: Vec<String>,
    pub(super) count: u64,
    pub(super) bytes: u64,
    pub(super) unmeasured: bool,
    pub(super) deadline: Option<std::time::Instant>,
}

impl ForeignEntries {
    pub(super) fn add(&mut self, directory: &Path) {
        let _span = crate::phase_telemetry::span("storage_archives_foreign_scan");
        let deadline = *self
            .deadline
            .get_or_insert_with(|| std::time::Instant::now() + FOREIGN_MEASURE_BUDGET);
        let device = super::super::device_of(directory);
        for name in super::super::foreign_archive_entries(directory) {
            crate::phase_telemetry::add("storage_archive_foreign_entry", std::time::Duration::ZERO);
            self.count += 1;
            let mut usage = super::super::Usage::default();
            let mut pending = vec![directory.join(&name)];
            let finished = device.is_some_and(|device| {
                super::super::walk_until(
                    &mut pending,
                    &mut usage,
                    device,
                    deadline,
                    super::super::BEAT_EVERY,
                    &mut || {},
                )
            });
            self.unmeasured |= !finished;
            self.bytes += usage.bytes;
            if self.names.len() < FOREIGN_NAMED {
                self.names
                    .push(directory.join(&name).to_string_lossy().into_owned());
            }
        }
    }

    fn value(&self) -> Value {
        json!({
            "count": self.count,
            "bytes": self.bytes,
            "measured": !self.unmeasured,
            "paths": self.names,
        })
    }
}

pub(super) fn archives(json_output: bool) -> u8 {
    let Some(host_state) = crate::host_state::default_host_state_dir() else {
        eprintln!("Error: the host state directory cannot be resolved");
        return crate::exit_status::ENVIRONMENT;
    };
    let value = archives_value(&host_state);
    if json_output {
        println!("{value}");
        return crate::exit_status::SUCCESS;
    }
    let rows = value["archives"].as_array().cloned().unwrap_or_default();
    let staging = value["unfinished_staging"].as_array();
    if rows.is_empty() && staging.is_some_and(|staging| !staging.is_empty()) {
        println!("no finished recovery archive");
    } else {
        println!("{} recovery archive(s)", rows.len());
    }
    for row in rows {
        println!(
            "  {}  {}  {}  created {}  expires {}{}",
            row["id"].as_str().unwrap_or("?"),
            human(row["bytes"].as_u64().unwrap_or(0)),
            if row["landed"] == true {
                "landed"
            } else {
                "unlanded"
            },
            row["created_ms"]
                .as_u64()
                .map_or_else(|| "unknown".to_string(), |ms| ms.to_string()),
            row["expires_ms"]
                .as_u64()
                .map_or_else(|| "never".to_string(), |ms| ms.to_string()),
            if row["kept"] == true { "  kept" } else { "" }
        );
    }
    let foreign = &value["foreign_entries"];
    if foreign["count"].as_u64().is_some_and(|count| count > 0) {
        println!(
            "  {} foreign entr{} (not recognised as recovery archives; inspect before removing)  {}{}",
            foreign["count"],
            if foreign["count"] == 1 { "y" } else { "ies" },
            human(foreign["bytes"].as_u64().unwrap_or(0)),
            if foreign["measured"] == true {
                ""
            } else {
                " (partly measured)"
            }
        );
    }
    for entry in staging.into_iter().flatten() {
        println!(
            "  unfinished staging  {}  {}  (copies of an attempt that did not finish; never expired)",
            entry["path"].as_str().unwrap_or("?"),
            entry["bytes"]
                .as_u64()
                .map_or_else(|| "size unknown".to_string(), human)
        );
    }
    crate::exit_status::SUCCESS
}
