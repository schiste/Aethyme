//! What an orphan residue scan has counted against its bounds.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl OrphanResidueBudget {
    pub(super) fn record_name(&mut self, name_bytes: usize) -> Result<(), String> {
        self.check_deadline()?;
        self.traversal_entries = self.traversal_entries.saturating_add(1);
        if self.traversal_entries > MAX_ORPHAN_RESIDUE_ENTRIES {
            return Err(format!(
                "orphan residue exceeds the {}-entry safety limit",
                MAX_ORPHAN_RESIDUE_ENTRIES
            ));
        }
        self.enumerated_entries = self.enumerated_entries.saturating_add(1);
        if self.enumerated_entries > self.max_enumerated_entries {
            return Err("orphan residue exceeds its total enumeration safety limit".into());
        }
        self.enumerated_name_bytes = self.enumerated_name_bytes.saturating_add(name_bytes);
        if self.enumerated_name_bytes > self.max_enumerated_name_bytes {
            return Err("orphan residue exceeds its total name-byte safety limit".into());
        }
        Ok(())
    }

    pub(super) fn retain_path(&mut self, parent: &str, name: &str) -> Result<(), String> {
        let relative_bytes = parent
            .len()
            .checked_add(if parent.is_empty() { 0 } else { 1 })
            .and_then(|bytes| bytes.checked_add(name.len()))
            .ok_or_else(|| "orphan residue path size overflow".to_string())?;
        let retained_bytes = relative_bytes
            .checked_add(name.len())
            .ok_or_else(|| "orphan residue path size overflow".to_string())?;
        self.snapshot_path_bytes = self.snapshot_path_bytes.saturating_add(retained_bytes);
        if self.snapshot_path_bytes > self.max_snapshot_path_bytes {
            return Err("orphan residue exceeds its retained path safety limit".into());
        }
        Ok(())
    }

    pub(super) fn begin_removal_pass(&mut self) {
        self.traversal_entries = 0;
    }
}
