//! Composing supervised services.

use super::{Services, StoreWatch, SupervisorWork, TickOutcome};

impl SupervisorWork for Services {
    fn tick(&mut self) -> TickOutcome {
        let mut needs_supervisor = false;
        for service in &mut self.0 {
            needs_supervisor |= service.tick().needs_supervisor;
        }
        TickOutcome { needs_supervisor }
    }
}

impl SupervisorWork for StoreWatch {
    fn tick(&mut self) -> TickOutcome {
        let needs = match super::super::store::EnvironmentStore::open_read_only(&self.store_path) {
            Ok(None) => false,
            Ok(Some(store)) => store.any_needs_supervisor().unwrap_or(true),
            Err(_) => true,
        };
        TickOutcome {
            needs_supervisor: needs,
        }
    }
}
