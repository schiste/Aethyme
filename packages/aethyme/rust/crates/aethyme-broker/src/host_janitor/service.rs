//! The opt-in, machine-wide macOS LaunchAgent `com.aethyme.host-janitor`.
//!
//! Same verbs and safety as the per-repository GC sweep service
//! ([`crate::gc_sweep_service`]), for one service per user instead of one per
//! repository: a plan bound to the installer-managed immutable router and
//! engine pair ([`crate::gc_sweep_service::runtime_pair`]) and identified by
//! its digest; `install --confirm <digest>` publishes exactly the reviewed
//! files without replacing anything and never loads them; `activate` and
//! `deactivate` are single bounded `launchctl` calls with a control receipt;
//! `uninstall` requires launchd to report the label not loaded; `refresh`
//! rebinds the service to the running runtime (also run by `aethyme update`).
//!
//! The unit runs `aethyme storage janitor run --scheduled --json` every 1800
//! seconds at background priority. A tick refuses unless it runs from the
//! plan's pinned router with the plan's generation.

use crate::gc_sweep_service::RuntimePair;
use crate::scheduled_service::launchd::{LabelState, Observation};
use crate::scheduled_service::{absolute_directory, digest, executable, invalid, text, xml};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io;
use std::path::{Path, PathBuf};

mod command_line;
mod control_commands;
mod control_record;
mod environment;
mod install_command;
mod launchctl;
mod launchd_names;
mod legacy;
mod lost_unit;
mod plan;
mod plan_checks;
mod refreshing;
mod status_report;
mod tick_checks;
mod unit_install;
mod unit_removal;

pub use command_line::cli;
use control_commands::control;
use control_commands::rebind;
use control_record::plan_view;
use control_record::read_control;
use control_record::write_control;
pub use environment::current_plan;
use environment::home;
use environment::uid;
use install_command::install;
#[cfg(target_os = "macos")]
use launchctl::label_state;
#[cfg(not(target_os = "macos"))]
use launchctl::label_state;
#[cfg(target_os = "macos")]
use launchctl::launchctl;
#[cfg(not(target_os = "macos"))]
use launchctl::launchctl;
use launchd_names::bootout_args;
use launchd_names::bootstrap_args;
use launchd_names::observation_name;
use launchd_names::state_name;
pub use legacy::legacy_service;
pub use legacy::legacy_service_in;
use lost_unit::forget_lost_installation;
pub use plan::Plan;
use plan::runtime_of;
pub use plan_checks::load;
use plan_checks::load_record;
use refreshing::refresh;
#[cfg(target_os = "macos")]
pub use refreshing::refresh_for_update;
use status_report::status;
pub use tick_checks::verify_scheduled_tick;
pub use unit_install::install_files;
use unit_removal::remove_installed;

pub const LABEL: &str = "com.aethyme.host-janitor";

/// The label of the shell-script janitor this service replaces.
pub const LEGACY_LABEL: &str = "com.aeptus.disk-janitor";

const SERVICE_DIRECTORY: &str = "Library/Application Support/Aethyme/host-janitor-service";

const UNIT_DIRECTORY: &str = "Library/LaunchAgents";

const PLAN_SCHEMA: &str = "aethyme.host-janitor-service-plan/v1";

const CONTROL_SCHEMA: &str = "aethyme.host-janitor-service-control/v1";

const ENV_GENERATION: &str = "AETHYME_HOST_JANITOR_GENERATION";

pub const INTERVAL_SECONDS: u64 = 1800;

const PLAN_FILE: &str = "plan.json";

const CONTROL_FILE: &str = "control.json";

const REFRESH_COMMAND: &str = "aethyme storage janitor service refresh";

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn runtime(root: &Path) -> RuntimePair {
        let managed = root.join("managed");
        let version = managed.join("versions/v1.2.3");
        std::fs::create_dir_all(&version).unwrap();
        for name in ["aethyme", "aethyme-engine-cli"] {
            std::fs::write(version.join(name), b"binary").unwrap();
            std::fs::set_permissions(version.join(name), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        RuntimePair {
            managed_root: managed,
            version_directory: version.clone(),
            runtime_version: "1.2.3".into(),
            runtime_build_identity: "1.2.3 (build_revision=abc)".into(),
            router: version.join("aethyme"),
            engine: version.join("aethyme-engine-cli"),
            router_sha256: "a".repeat(64),
            engine_sha256: "b".repeat(64),
        }
    }

    fn home(root: &Path) -> PathBuf {
        let home = root.join("home & <me>");
        std::fs::create_dir_all(&home).unwrap();
        home.canonicalize().unwrap()
    }

    #[test]
    fn the_plan_is_deterministic_escaped_and_bound_to_its_runtime() {
        let tmp = tempfile::tempdir().unwrap();
        let home = home(tmp.path());
        let pair = runtime(tmp.path());
        let first = Plan::from_runtime(&home, 501, &pair).unwrap();
        let second = Plan::from_runtime(&home, 501, &pair).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.digest.len(), 64);
        assert_ne!(first.digest, first.generation);
        assert_eq!(first.label, "com.aethyme.host-janitor");
        assert!(
            first
                .unit
                .contains("<key>StartInterval</key><integer>1800</integer>")
        );
        assert!(first.unit.contains("<string>storage</string><string>janitor</string><string>run</string><string>--scheduled</string>"));
        assert!(first.unit.contains("home &amp; &lt;me&gt;"));
        assert!(first.unit.contains("<key>RunAtLoad</key><false/>"));
        assert!(first.unit.contains("<key>LowPriorityIO</key><true/>"));
        assert!(first.unit.contains(&format!(
            "<key>{ENV_GENERATION}</key><string>{}</string>",
            first.generation
        )));
        assert!(
            first
                .unit_path
                .ends_with("Library/LaunchAgents/com.aethyme.host-janitor.plist")
        );
        assert!(first.directory.ends_with("Aethyme/host-janitor-service"));
        let mut other = pair.clone();
        other.router_sha256 = "c".repeat(64);
        let changed = Plan::from_runtime(&home, 501, &other).unwrap();
        assert_ne!(changed.digest, first.digest);
        assert_ne!(changed.generation, first.generation);
        assert!(Plan::from_runtime(&home, 0, &pair).is_err(), "never root");
    }

    #[test]
    fn installed_files_load_only_while_they_rederive_exactly() {
        let tmp = tempfile::tempdir().unwrap();
        let home = home(tmp.path());
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        let plan = Plan::from_runtime(&home, uid, &runtime(tmp.path())).unwrap();
        assert!(load(&home, uid).unwrap().is_none());
        let created = install_files(&plan).unwrap();
        assert_eq!(created.len(), 2);
        assert!(install_files(&plan).unwrap().is_empty(), "idempotent");
        let (loaded, bytes) = load(&home, uid).unwrap().unwrap();
        assert_eq!(loaded, plan);
        // An edited unit is refused; so is an edited plan.
        let unit = plan.unit_path.clone();
        std::fs::write(&unit, plan.unit.replace("1800", "60")).unwrap();
        assert!(
            load(&home, uid)
                .unwrap_err()
                .to_string()
                .contains("unit changed")
        );
        std::fs::write(&unit, &plan.unit).unwrap();
        let mut edited = plan.clone();
        edited.interval_seconds = 60;
        std::fs::write(
            plan.directory.join(PLAN_FILE),
            serde_json::to_vec(&edited).unwrap(),
        )
        .unwrap();
        assert!(load(&home, uid).is_err());
        std::fs::write(plan.directory.join(PLAN_FILE), &bytes).unwrap();
        remove_installed(&plan, &bytes).unwrap();
        assert!(load(&home, uid).unwrap().is_none());
        assert!(!unit.exists());
    }

    #[test]
    fn a_different_installed_plan_is_never_overwritten_by_install_files() {
        let tmp = tempfile::tempdir().unwrap();
        let home = home(tmp.path());
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        let pair = runtime(tmp.path());
        let plan = Plan::from_runtime(&home, uid, &pair).unwrap();
        install_files(&plan).unwrap();
        let mut other = pair;
        other.engine_sha256 = "d".repeat(64);
        let fresh = Plan::from_runtime(&home, uid, &other).unwrap();
        assert!(
            install_files(&fresh)
                .unwrap_err()
                .to_string()
                .contains("refusing to overwrite")
        );
    }

    #[test]
    fn a_record_whose_unit_file_is_gone_can_be_installed_again() {
        let tmp = tempfile::tempdir().unwrap();
        let home = home(tmp.path());
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        let pair = runtime(tmp.path());
        let old = Plan::from_runtime(&home, uid, &pair).unwrap();
        let forget = |state| forget_lost_installation(&home, uid, move |_, _| state);
        assert!(!forget(LabelState::NotLoaded).unwrap(), "nothing recorded");
        install_files(&old).unwrap();
        assert!(!forget(LabelState::NotLoaded).unwrap(), "the unit is there");

        // Someone moved ~/Library/LaunchAgents away, then updated.
        std::fs::remove_dir_all(home.join("Library/LaunchAgents")).unwrap();
        assert!(
            load(&home, uid)
                .unwrap_err()
                .to_string()
                .contains("janitor service plan")
        );
        for state in [LabelState::Loaded, LabelState::Unknown] {
            assert!(!forget(state).unwrap(), "launchd may still run it");
        }
        assert!(load_record(&home, uid).unwrap().is_some());
        assert!(forget(LabelState::NotLoaded).unwrap());

        let mut updated = pair;
        updated.engine_sha256 = "d".repeat(64);
        let fresh = Plan::from_runtime(&home, uid, &updated).unwrap();
        install_files(&fresh).unwrap();
        assert_eq!(load(&home, uid).unwrap().unwrap().0, fresh);
    }

    #[test]
    fn the_legacy_script_service_is_detected_and_named_with_its_removal() {
        let tmp = tempfile::tempdir().unwrap();
        let home = home(tmp.path());
        assert!(legacy_service_in(&home, 501, |_, _| LabelState::NotLoaded).is_none());
        let loaded = legacy_service_in(&home, 501, |_, label| {
            assert_eq!(label, LEGACY_LABEL);
            LabelState::Loaded
        })
        .unwrap();
        assert!(!loaded.unit_present);
        assert_eq!(loaded.scheduler_state, "loaded");
        let agents = home.join("Library/LaunchAgents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::write(agents.join("com.aeptus.disk-janitor.plist"), b"<plist/>").unwrap();
        let legacy = legacy_service_in(&home, 501, |_, _| LabelState::Unknown).unwrap();
        assert!(legacy.unit_present);
        assert!(
            legacy
                .next_action
                .starts_with("launchctl bootout gui/501/com.aeptus.disk-janitor; rm ")
        );
        assert!(legacy.advice.contains("Cargo"));
    }
}
