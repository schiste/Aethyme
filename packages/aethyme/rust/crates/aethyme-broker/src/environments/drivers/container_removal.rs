//! Removing project containers with a retry.

use crate::environments::exec::DriverError;
use std::time::Duration;

/// Retry a failed exact-ID removal only while that ID is still in this project.
/// An absent ID also covers the race where another cleanup already removed it.
pub(in crate::environments) fn remove_project_container_with_retry(
    id: &str,
    mut remove: impl FnMut(&str) -> Result<(), DriverError>,
    mut project_ids: impl FnMut() -> Result<Vec<String>, DriverError>,
) -> Result<(), DriverError> {
    const ATTEMPTS: usize = 3;
    for attempt in 0..ATTEMPTS {
        match remove(id) {
            Ok(()) => return Ok(()),
            Err(error) => {
                if !project_ids()?.iter().any(|candidate| candidate == id) {
                    return Ok(());
                }
                if attempt + 1 == ATTEMPTS {
                    return Err(error);
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
    unreachable!()
}
