//! Storage migration, current policy and unattended pacing.

use super::*;

/// See `background_priority::set_storage_migration_io`.
pub(crate) fn set_storage_migration_io(ordinary: bool) -> bool {
    background_priority::set_storage_migration_io(ordinary)
}

/// This process's disk I/O policy, as a telemetry label.
pub(crate) fn current_io_policy() -> &'static str {
    background_priority::current_io_policy()
}

/// Install the unattended-deletion pacer for the detached worker's thread,
/// reading `[cleanup] unattended_unlinks_per_second` from `main_root`.
pub(crate) fn install_unattended_deletion_pacing(
    main_root: &Path,
    priority: BackgroundPriority,
) -> unattended_pacing::UnattendedPacingScope {
    let (rate, config_error) = unattended_pacing::load_unlink_rate(main_root);
    let scope = unattended_pacing::install(
        unattended_pacing::UnattendedPacer::new(
            rate,
            Box::new(unattended_pacing::SystemClock),
            Box::new(unattended_pacing::SystemPressure::new()),
        )
        .with_host_directory(host_deleter_lock_directory()),
    );
    unattended_pacing::record_priority(priority);
    unattended_pacing::record_config_error(config_error);
    scope
}
