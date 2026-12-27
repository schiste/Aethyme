//! `broker resources` and `console`: host resource leases and the shared console.

use super::*;

mod console_command;
mod console_stop;
mod input;
mod lease_guards;
mod lease_views;
mod queue;
mod resources_command;
mod run_events;
mod unmanaged;

pub(super) use console_command::run_console;
pub(super) use console_stop::console_context;
use console_stop::console_stop_command;
#[cfg(test)]
use console_stop::console_stop_refusal;
use console_stop::stop_console;
pub(super) use input::parse_resource_duration;
pub(super) use input::read_resource_json;
#[cfg(test)]
use input::read_resource_json_with_hook;
pub(super) use input::write_private_grant;
use lease_guards::note_supervised_failure;
use lease_guards::refuse_environment_owned;
pub(super) use lease_views::render_host_lease;
pub(super) use lease_views::render_host_resource_explanation;
pub(super) use queue::ResourceAcquireFailure;
#[cfg(test)]
use queue::contention_advice;
use queue::emit_contention_advice;
use queue::record_resource_wait_metric;
use queue::render_queue_report;
pub(super) use resources_command::run_resources;
use run_events::format_phase_timings_ms;
use run_events::record_resource_run_phase;
use run_events::serialize_timed_resource_run_report;
use run_events::write_resource_run_event;
pub(super) use unmanaged::run_unmanaged_console;
pub(super) use unmanaged::unmanaged_notice;

pub(super) const HOST_RESOURCE_INPUT_MAX_BYTES: u64 = 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::console_stop_refusal;
    use crate::console::ConsoleHolderIdentity;
    use crate::{
        ConsoleCheckoutStatus, ConsoleHealth, ConsoleStaleReason, HostLeaseState, HostResourceLease,
    };

    #[test]
    fn resource_json_reads_regular_files_and_rejects_invalid_or_oversize_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("request.json");
        std::fs::write(&path, br#"{"request_id":"owned"}"#).unwrap();
        let value: serde_json::Value = super::read_resource_json(&path).unwrap();
        assert_eq!(value["request_id"], "owned");
        std::fs::write(&path, b"not json").unwrap();
        assert!(super::read_resource_json::<serde_json::Value>(&path).is_err());
        std::fs::File::create(&path)
            .unwrap()
            .set_len(super::HOST_RESOURCE_INPUT_MAX_BYTES + 1)
            .unwrap();
        let error = super::read_resource_json::<serde_json::Value>(&path).unwrap_err();
        assert!(
            matches!(error, super::UsageError::Message(ref message) if message.contains("exceeds")),
            "{error:?}"
        );
        assert!(super::read_resource_json::<serde_json::Value>(dir.path()).is_err());
    }

    #[test]
    fn disconnected_progress_reader_does_not_abort_supervision() {
        struct Disconnected;
        impl std::io::Write for Disconnected {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        super::write_resource_run_event(Disconnected, false, "request", "running");
        super::write_resource_run_event(Disconnected, true, "request", "running");
    }

    #[test]
    fn resource_json_rejects_growth_after_descriptor_verification() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("request.json");
        std::fs::write(&path, b"{}").unwrap();
        let error = super::read_resource_json_with_hook::<serde_json::Value>(&path, || {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_len(super::HOST_RESOURCE_INPUT_MAX_BYTES + 1)
                .unwrap();
        })
        .unwrap_err();
        assert!(
            matches!(error, super::UsageError::Message(ref message) if message.contains("exceeds")),
            "{error:?}"
        );
    }

    #[test]
    fn resource_json_rejects_same_size_mutation_after_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("request.json");
        std::fs::write(&path, b"[1]").unwrap();
        let error = super::read_resource_json_with_hook::<serde_json::Value>(&path, || {
            let mut file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            std::io::Write::write_all(&mut file, b"[2]").unwrap();
            // Set an explicit distinct timestamp; no timing-based filesystem assumption.
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(42))
                .unwrap();
        })
        .unwrap_err();
        assert!(
            matches!(error, super::UsageError::Message(ref message) if message.contains("changed while reading")),
            "{error:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn resource_json_rejects_symlinks_and_fifo_without_waiting_for_a_writer() {
        use std::os::unix::ffi::OsStrExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("request.json");
        let target = dir.path().join("target.json");
        std::fs::write(&target, b"{}").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(super::read_resource_json::<serde_json::Value>(&path).is_err());
        std::fs::remove_file(&path).unwrap();
        let fifo = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: the path is a live NUL-terminated buffer in our private directory.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let (send, receive) = std::sync::mpsc::channel();
        let worker_path = path.clone();
        let worker = std::thread::spawn(move || {
            send.send(super::read_resource_json::<serde_json::Value>(&worker_path).is_err())
                .unwrap();
        });
        let result = receive.recv_timeout(std::time::Duration::from_secs(3));
        // An implementation that blocks opening the FIFO must still terminate the test.
        let unblock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        if result.is_err() {
            // Keep the rescue endpoint open until the worker confirms it returned.
            // A second finite wait also avoids joining an unexpectedly stuck worker.
            receive
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap();
        }
        drop(unblock);
        worker.join().unwrap();
        assert!(result.unwrap());
    }

    #[test]
    fn pressure_action_resolves_through_the_public_advanced_surface() {
        let args = ["advanced", "resources", "pressure", "--json"].map(str::to_owned);
        let resolution = crate::cli::surface::resolve(&args);
        assert!(resolution.refusal.is_none(), "{:?}", resolution.refusal);
        assert_eq!(resolution.args, ["resources", "pressure", "--json"]);
    }

    #[test]
    fn only_waitable_contention_captures_owner_advice() {
        for code in [
            "capacity_policy_mismatch",
            "orphaned_holder",
            "invalid_request",
        ] {
            assert!(super::contention_advice(code, || panic!("must not sample")).is_none());
        }
        let advice = super::contention_advice("resource_contention", || {
            Some(crate::resource_pressure::Report::over_budget(201))
        })
        .unwrap();
        assert_eq!(advice["schema"], "aethyme.resource-contention-advice/v1");
        assert_eq!(advice["observation"], "available");
        assert_eq!(
            advice["report"]["memory_observation"],
            "session_inventory_over_budget"
        );
        assert_eq!(
            advice["reason"],
            "resource_contention_memory_pressure_unproven"
        );
        assert_eq!(advice["cleanup_authorized"], false);
    }

    #[test]
    fn unavailable_contention_advice_preserves_unknown_memory() {
        let advice = super::contention_advice("resource_contention", || None).unwrap();
        assert_eq!(advice["observation"], "unavailable");
        assert!(advice["report"].is_null());
        assert_eq!(advice["cleanup_authorized"], false);
    }

    const PROVEN: ConsoleHolderIdentity = ConsoleHolderIdentity::Proven;

    fn lease(state: HostLeaseState, holder_pid: Option<u32>) -> HostResourceLease {
        HostResourceLease {
            lease_id: "0123456789abcdef0123456789abcdef".into(),
            request_id: "r".into(),
            repository: "repo".into(),
            worktree_fingerprint: "fp".into(),
            run_id: "run".into(),
            generation: 1,
            state,
            holder_pid,
            created_at: 0,
            expires_at: 0,
            released_at: None,
            allocations: Vec::new(),
        }
    }

    fn health(checkout: ConsoleCheckoutStatus, holder_alive: Option<bool>) -> ConsoleHealth {
        ConsoleHealth {
            checkout,
            holder_alive,
            stale_reasons: if checkout == ConsoleCheckoutStatus::Missing {
                vec![ConsoleStaleReason::WorktreeMissing]
            } else {
                Vec::new()
            },
        }
    }

    #[test]
    fn a_stale_console_with_a_live_active_holder_may_be_stopped() {
        let lease = lease(HostLeaseState::Active, Some(42));
        let health = health(ConsoleCheckoutStatus::Missing, Some(true));
        assert_eq!(console_stop_refusal(&lease, &health, false, PROVEN), None);
    }

    #[test]
    fn a_live_console_needs_force() {
        let lease = lease(HostLeaseState::Active, Some(42));
        let health = health(ConsoleCheckoutStatus::Present, Some(true));
        let refusal = console_stop_refusal(&lease, &health, false, PROVEN).unwrap();
        assert!(refusal.contains("--force"), "{refusal}");
        assert_eq!(console_stop_refusal(&lease, &health, true, PROVEN), None);
    }

    /// `--force` overrides only the live-console guard, never the identity
    /// guards: a wrong pid is not made right by insisting.
    #[test]
    fn force_never_signals_an_unproven_holder() {
        let missing = health(ConsoleCheckoutStatus::Missing, Some(true));
        let expired = lease(HostLeaseState::Quarantined, Some(42));
        assert!(console_stop_refusal(&expired, &missing, true, PROVEN).is_some());
        let active = lease(HostLeaseState::Active, Some(42));
        let replaced = ConsoleHolderIdentity::Replaced;
        assert!(console_stop_refusal(&active, &missing, true, replaced).is_some());
        let unheld = lease(HostLeaseState::Active, None);
        assert!(console_stop_refusal(&unheld, &missing, true, PROVEN).is_some());
    }

    /// A pid whose start time this host cannot report may have been reused;
    /// unknown is refused like reused, even for a stale console under --force.
    #[test]
    fn an_unproven_holder_is_refused_even_with_force() {
        let lease = lease(HostLeaseState::Active, Some(42));
        let missing = health(ConsoleCheckoutStatus::Missing, Some(true));
        let unproven = ConsoleHolderIdentity::Unproven;
        let refusal = console_stop_refusal(&lease, &missing, true, unproven).unwrap();
        assert!(refusal.contains("cannot prove pid 42"), "{refusal}");
    }

    /// Without a verified marker the lease is tied to no checkout, so a
    /// live console of uncertain ownership is never signalled.
    #[test]
    fn a_console_of_unknown_ownership_is_refused_even_with_force() {
        let lease = lease(HostLeaseState::Active, Some(42));
        let unknown = health(ConsoleCheckoutStatus::Unknown, Some(true));
        let refusal = console_stop_refusal(&lease, &unknown, true, PROVEN).unwrap();
        assert!(refusal.contains("ownership is unproven"), "{refusal}");
    }

    #[test]
    fn a_gone_holder_points_at_resource_reap() {
        let lease = lease(HostLeaseState::Active, Some(42));
        let health = health(ConsoleCheckoutStatus::Missing, Some(false));
        let refusal = console_stop_refusal(&lease, &health, true, PROVEN).unwrap();
        let command = refusal.split('`').nth(1).expect("recovery command");
        assert_eq!(command, "aethyme broker gc reap");
        let args = command
            .strip_prefix("aethyme broker ")
            .unwrap()
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let resolved = crate::cli::surface::resolve(&args);
        assert_eq!(resolved.refusal, None);
        assert_eq!(resolved.args, ["resources", "reap"]);
    }
}
