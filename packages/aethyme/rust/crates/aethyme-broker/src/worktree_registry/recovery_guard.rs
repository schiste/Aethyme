//! Initialising a fresh registry after its root was recovered.

use super::*;

impl FreshRootRegistryRecoveryGuard {
    pub(crate) fn observation(&self) -> &FreshRootRegistryObservation {
        &self.observation
    }

    pub(crate) fn ensure_initialized_after_root(&mut self) -> io::Result<()> {
        if self.observation.state != FreshRootRegistryState::MissingDatabase {
            return Ok(());
        }
        if self.exclusion.is_none() {
            self.create_or_acquire_recovery_lock()?;
        }
        let latest = observe_fresh_root_registry_locked(
            &self.host_operation_database,
            &self.root,
            &self.expected_marker,
            self.expected_source,
        )?;
        match latest.state {
            FreshRootRegistryState::MissingDatabase => {
                initialize_fresh_recovery_registry(&self.host_operation_database)?;
            }
            FreshRootRegistryState::ExistingNoTargetRow
            | FreshRootRegistryState::ExactTargetRow => {
                // A cooperating registrar may have initialized the registry
                // between the read-only plan and this process acquiring the
                // previously absent lock. Its exact schema and target state
                // are revalidated under the acquired lock.
            }
        }
        self.observation = observe_fresh_root_registry_locked(
            &self.host_operation_database,
            &self.root,
            &self.expected_marker,
            self.expected_source,
        )?;
        Ok(())
    }

    pub(crate) fn check_capacity_before_marker(&mut self) -> io::Result<()> {
        if self.exclusion.is_none() {
            return Err(invalid("recovery registry exclusion is not held"));
        }
        let current = observe_fresh_root_registry_locked(
            &self.host_operation_database,
            &self.root,
            &self.expected_marker,
            self.expected_source,
        )?;
        match current.state {
            FreshRootRegistryState::MissingDatabase => {
                return Err(invalid("fresh recovery registry is still missing"));
            }
            FreshRootRegistryState::ExistingNoTargetRow
                if current.row_count.unwrap_or(usize::MAX) >= MAX_RECORDS =>
            {
                return Err(invalid(
                    "worktree registry is full; recovery will not create the root marker or prune existing rows",
                ));
            }
            FreshRootRegistryState::ExistingNoTargetRow
            | FreshRootRegistryState::ExactTargetRow => {}
        }
        self.observation = current;
        Ok(())
    }
}
