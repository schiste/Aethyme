//! Listing the host's processes.

use super::*;

impl ProcessTable {
    /// The host's process table from the native listing only: never a `ps`
    /// child and never a timeout. `None` when it is denied or fails, and
    /// always off macOS, where there is no native listing.
    #[cfg(target_os = "macos")]
    pub(crate) fn observe_native() -> Option<Self> {
        native_process_table::snapshot().ok()
    }

    /// See the macOS form: there is no native listing elsewhere.
    #[cfg(all(test, not(target_os = "macos")))]
    pub(crate) fn observe_native() -> Option<Self> {
        None
    }

    /// Snapshot the host's process table. On macOS the table is listed
    /// natively, without spawning a child a sandboxed caller may be refused;
    /// `ps` remains the fallback there and the only source elsewhere.
    pub(crate) fn observe() -> ProcessTableObservation {
        #[cfg(target_os = "macos")]
        let native_denied = match native_process_table::snapshot() {
            Ok(table) => {
                crate::phase_telemetry::add("holder_process_table_native", Duration::ZERO);
                return ProcessTableObservation::Complete(table);
            }
            Err(native_process_table::Failure::Denied) => {
                crate::phase_telemetry::add("holder_process_table_native_denied", Duration::ZERO);
                true
            }
            Err(native_process_table::Failure::Failed) => {
                crate::phase_telemetry::add("holder_process_table_native_fallback", Duration::ZERO);
                false
            }
        };
        #[cfg(not(target_os = "macos"))]
        let native_denied = false;
        let mut command = Command::new(crate::system_programs::ps());
        command.args(["-A", "-o", "pid=,ppid=,lstart=,args="]);
        match Self::observe_with_budget(
            &mut command,
            PROCESS_TABLE_TIMEOUT,
            PROCESS_TABLE_STREAM_LIMIT,
        ) {
            // Both sources refused, or `ps` alone was refused: no retry in
            // this command will see the table.
            ProcessTableObservation::Failed if native_denied => ProcessTableObservation::Denied,
            // The native refusal was not the caller's sandbox after all:
            // `ps` listed the table. Counted apart so the native counter is
            // not read as the number of refused commands.
            observation @ ProcessTableObservation::Complete(_) if native_denied => {
                crate::phase_telemetry::add(
                    "holder_process_table_native_denied_ps_complete",
                    Duration::ZERO,
                );
                observation
            }
            observation => observation,
        }
    }
}
