//! Listing registered roots.

use super::*;

pub(crate) fn inventory(host_database: &Path, deadline: Option<Instant>) -> Inventory {
    let mut result = Inventory {
        complete: true,
        ..Inventory::default()
    };
    let inspected = (|| -> io::Result<()> {
        // Chosen before opening: the open itself reads the schema version, so
        // narrowing the wait afterwards would already have spent it.
        let busy_timeout = deadline.map_or(REGISTRY_BUSY_TIMEOUT, |deadline| {
            deadline
                .saturating_duration_since(Instant::now())
                .min(REGISTRY_BUSY_TIMEOUT)
        });
        let connection = open_registry_with_mode(host_database, false, false, busy_timeout)?;
        let mut cursor = String::new();
        let mut bytes = 0;
        let mut count = 0;
        loop {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Err(invalid("worktree history inspection budget expired"));
            }
            let entries = page(&connection, &cursor)?;
            if entries.is_empty() {
                break;
            }
            for (key, payload) in &entries {
                count += 1;
                bytes += payload.len();
                if count > MAX_RECORDS
                    || bytes > MAX_INVENTORY_BYTES
                    || deadline.is_some_and(|deadline| Instant::now() >= deadline)
                {
                    return Err(invalid("worktree history inspection budget expired"));
                }
                let record = decode(key, payload)?;
                match root_still_present(&record) {
                    Ok(true) => result.roots.push(record),
                    Ok(false) => {}
                    Err(error) => {
                        result.complete = false;
                        let next = identity_recovery_command(host_database, &record)
                            .map(|command| format!("; next: {command}"))
                            .unwrap_or_default();
                        result.issues.push(format!(
                            "registered root {} uninspected: {error}{next}",
                            record.root.display()
                        ));
                    }
                }
            }
            cursor = entries.last().expect("nonempty page").0.clone();
            if entries.len() < PAGE_RECORDS {
                break;
            }
        }
        Ok(())
    })();
    if let Err(error) = inspected {
        result.complete = false;
        result
            .issues
            .push(format!("worktree root history unavailable: {error}"));
    }
    result.roots.sort_by(|a, b| a.root.cmp(&b.root));
    result
}
