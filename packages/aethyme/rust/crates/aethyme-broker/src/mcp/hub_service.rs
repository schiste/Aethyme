//! An opt-in per-user launchd agent that owns the shared MCP hub (macOS).
//!
//! A hub started by `connect` inherits the sandbox, environment and process
//! tree of whichever agent asked first: a sandboxed agent's hub cannot read
//! the Keychain, and a hub started from a terminal dies with that
//! environment's cleanup. launchd starts the hub in the user's GUI domain
//! instead, so it never inherits an agent's sandbox and can read the
//! Keychain.
//!
//! Trust model: a hub never runs the argv, cwd or environment a client
//! sends. Outside every sandbox that would let a sandboxed agent run any
//! command as the user, so the unit starts `hub serve <dir> --launchd`,
//! which refuses such attaches (`client_commands_refused`). `connect`
//! instead names the server (`attach_by_name`); the hub refuses sandboxed or
//! foreign peers, loads the configuration itself, runs only a trusted entry
//! and recomputes the key. See [`super::hub_trust`]. `connect` uses this
//! agent only when it is installed and current, and starts the hub through
//! `launchctl kickstart`; otherwise it starts a hub with `hub launch`.
//!
//! Nothing here installs itself: `aethyme mcp hub service install` writes
//! `~/Library/LaunchAgents/dev.aethyme.mcp-hub.plist` and bootstraps it,
//! `uninstall` boots it out and removes the file, `status` reports. The
//! agent is not started at load and has no schedule. A crashed hub is
//! restarted by launchd (`KeepAlive` on a non-zero exit only).

// launchd exists only on macOS: elsewhere the unit helpers are compiled for
// the shared CLI surface but only reached from macOS-gated callers.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::ffi::OsString;

use crate::scheduled_service::{executable, invalid, text, xml};
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The launchd label, and the unit's file stem.
pub const LABEL: &str = "dev.aethyme.mcp-hub";

/// The status schema.
pub const SCHEMA: &str = "aethyme.mcp-hub-service/v1";

const UNIT_DIRECTORY: &str = "Library/LaunchAgents";
const MAX_UNIT_BYTES: u64 = 64 * 1024;

/// What launchd answered to one `launchctl` call.
#[cfg(any(target_os = "macos", test))]
pub(crate) use crate::scheduled_service::launchd::Observation;

mod kickstart;
mod launchctl;
mod lifecycle;
mod readiness;
mod run;
mod unit;
mod unit_file;

#[cfg(any(target_os = "macos", test))]
#[cfg(test)]
pub(crate) use kickstart::kickstart_with;
#[cfg(target_os = "macos")]
pub(crate) use kickstart::start;
#[cfg(not(target_os = "macos"))]
pub(crate) use kickstart::start;
#[cfg(any(target_os = "macos", test))]
use launchctl::loaded;
#[cfg(any(target_os = "macos", test))]
use launchctl::{domain, target};
#[cfg(any(target_os = "macos", test))]
pub(crate) use lifecycle::{install_with, status_with, uninstall_with};
#[cfg(target_os = "macos")]
pub(crate) use readiness::service_ready;
#[cfg(not(target_os = "macos"))]
pub(crate) use readiness::service_ready;
#[cfg(target_os = "macos")]
use run::current_plan;
pub use run::run;
use unit::program_block;
pub use unit::{Plan, plan, render_unit};
#[cfg(any(target_os = "macos", test))]
use unit_file::{unit_is_current, unit_is_identical};

/// One `launchctl` call; the real one on macOS, a recorder in tests.
#[cfg(any(target_os = "macos", test))]
pub(crate) type Runner<'a> = &'a dyn Fn(&[String]) -> io::Result<Observation>;

/// What `status` reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub unit_path: PathBuf,
    /// A unit file exists.
    pub installed: bool,
    /// It starts this binary on this directory. A file from another build
    /// is `installed` but not `current`, and `connect` ignores it.
    pub current: bool,
    /// launchd has the label loaded in the user's GUI domain; `None` when
    /// launchd could not be asked.
    pub loaded: Option<bool>,
}

impl Status {
    pub fn to_json(&self, hub: Option<&Value>) -> Value {
        json!({
            "schema": SCHEMA,
            "label": LABEL,
            "unit_path": self.unit_path,
            "installed": self.installed,
            "current": self.current,
            "loaded": self.loaded,
            "hub": hub.map(|hub| json!({"pid": hub.get("pid"), "build": hub.get("build")})),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    struct Fixture {
        _dir: tempfile::TempDir,
        plan: Plan,
        calls: RefCell<Vec<String>>,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let home = root.join("home");
            let directory = root.join("state/mcp/hub");
            fs::create_dir_all(&home).unwrap();
            let plan = plan(
                &home,
                501,
                &std::env::current_exe().unwrap(),
                &directory,
                &[
                    ("PATH".into(), "/usr/bin:/bin".into()),
                    ("AETHYME_HOST_STATE_DIR".into(), root.join("state").into()),
                    ("PATH".into(), "ignored duplicate".into()),
                ],
            )
            .unwrap();
            Self {
                _dir: dir,
                plan,
                calls: RefCell::new(Vec::new()),
            }
        }

        /// A launchctl that records calls and answers `print` from `loaded`.
        fn runner(&self, loaded: bool) -> impl Fn(&[String]) -> io::Result<Observation> + '_ {
            move |args| {
                self.calls.borrow_mut().push(args.join(" "));
                Ok(match args[0].as_str() {
                    "print" if !loaded => Observation::Refused,
                    _ => Observation::Success,
                })
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    #[test]
    fn the_unit_runs_the_hub_on_demand_and_restarts_it_only_after_a_crash() {
        let fixture = Fixture::new();
        let unit = render_unit(&fixture.plan).unwrap();
        assert!(unit.contains("<string>dev.aethyme.mcp-hub</string>"));
        for word in ["mcp", "hub", "serve"] {
            assert!(unit.contains(&format!("<string>{word}</string>")), "{unit}");
        }
        assert!(unit.contains(&format!(
            "<string>{}</string>",
            fixture.plan.directory.display()
        )));
        assert!(unit.contains("<key>RunAtLoad</key>\n  <false/>"), "{unit}");
        assert!(
            unit.contains("<key>SuccessfulExit</key>\n    <false/>"),
            "{unit}"
        );
        assert!(unit.contains("<string>/usr/bin:/bin</string>"), "{unit}");
        assert!(!unit.contains("ignored duplicate"), "{unit}");
        let hostile = Plan {
            environment: vec![("A".into(), "x</string><key>Evil".into())],
            ..fixture.plan.clone()
        };
        let unit = render_unit(&hostile).unwrap();
        assert!(unit.contains("x&lt;/string&gt;&lt;key&gt;Evil"), "{unit}");
    }

    #[test]
    fn a_plan_refuses_root_and_relative_paths() {
        let fixture = Fixture::new();
        let exe = &fixture.plan.executable;
        let directory = &fixture.plan.directory;
        assert!(plan(Path::new("/var/root"), 0, exe, directory, &[]).is_err());
        assert!(plan(Path::new("home"), 501, exe, directory, &[]).is_err());
        assert!(
            plan(
                &fixture.plan.home,
                501,
                Path::new("aethyme"),
                directory,
                &[]
            )
            .is_err()
        );
        assert!(plan(&fixture.plan.home, 501, exe, Path::new("hub"), &[]).is_err());
    }

    #[test]
    fn install_writes_only_under_the_given_home_and_bootstraps_once() {
        let fixture = Fixture::new();
        assert!(!fixture.plan.unit_path.exists());
        let before = status_with(&fixture.plan, &fixture.runner(false)).unwrap();
        assert!(!before.installed && !before.current && before.loaded == Some(false));
        let unchanged = install_with(&fixture.plan, &fixture.runner(false)).unwrap();
        assert!(!unchanged);
        assert!(fixture.plan.unit_path.starts_with(&fixture.plan.home));
        assert_eq!(
            fs::read_to_string(&fixture.plan.unit_path).unwrap(),
            render_unit(&fixture.plan).unwrap()
        );
        let calls = fixture.calls();
        assert!(
            calls
                .iter()
                .any(|call| call.starts_with("bootstrap gui/501 "))
        );
        assert!(
            !calls.iter().any(|call| call.starts_with("bootout")),
            "{calls:?}"
        );
        // Installed and loaded: nothing to do.
        fixture.calls.borrow_mut().clear();
        assert!(install_with(&fixture.plan, &fixture.runner(true)).unwrap());
        assert_eq!(fixture.calls(), ["print gui/501/dev.aethyme.mcp-hub"]);
    }

    #[test]
    fn a_changed_unit_is_booted_out_before_it_is_bootstrapped_again() {
        let fixture = Fixture::new();
        install_with(&fixture.plan, &fixture.runner(false)).unwrap();
        fs::write(&fixture.plan.unit_path, "<plist>old build</plist>").unwrap();
        let status = status_with(&fixture.plan, &fixture.runner(true)).unwrap();
        assert!(status.installed && !status.current);
        fixture.calls.borrow_mut().clear();
        assert!(!install_with(&fixture.plan, &fixture.runner(true)).unwrap());
        let calls = fixture.calls();
        let bootout = calls.iter().position(|call| call.starts_with("bootout"));
        let bootstrap = calls.iter().position(|call| call.starts_with("bootstrap"));
        assert!(bootout < bootstrap && bootout.is_some(), "{calls:?}");
    }

    #[test]
    fn a_refused_bootstrap_is_an_error_and_uninstall_removes_the_unit() {
        let fixture = Fixture::new();
        let refuse = |args: &[String]| -> io::Result<Observation> {
            Ok(match args[0].as_str() {
                "print" | "bootstrap" => Observation::Refused,
                _ => Observation::Success,
            })
        };
        assert!(install_with(&fixture.plan, &refuse).is_err());
        assert!(
            uninstall_with(&fixture.plan, &fixture.runner(false)).unwrap(),
            "the unit file was written before launchd refused"
        );
        assert!(!fixture.plan.unit_path.exists());
        fixture.calls.borrow_mut().clear();
        assert!(!uninstall_with(&fixture.plan, &fixture.runner(false)).unwrap());
        install_with(&fixture.plan, &fixture.runner(false)).unwrap();
        fixture.calls.borrow_mut().clear();
        assert!(uninstall_with(&fixture.plan, &fixture.runner(true)).unwrap());
        assert!(
            fixture
                .calls()
                .iter()
                .any(|call| call.starts_with("bootout"))
        );
        assert!(!fixture.plan.unit_path.exists());
    }

    #[test]
    fn another_callers_environment_does_not_make_the_unit_stale() {
        let fixture = Fixture::new();
        install_with(&fixture.plan, &fixture.runner(false)).unwrap();
        let other = Plan {
            environment: vec![("PATH".into(), "/opt/other/bin".into())],
            ..fixture.plan.clone()
        };
        let status = status_with(&other, &fixture.runner(true)).unwrap();
        assert!(status.installed && status.current, "{status:?}");
        // Installing again from that caller rewrites the unit.
        fixture.calls.borrow_mut().clear();
        assert!(!install_with(&other, &fixture.runner(true)).unwrap());
        assert!(
            fs::read_to_string(&other.unit_path)
                .unwrap()
                .contains("/opt/other/bin")
        );
    }

    #[test]
    fn kickstart_asks_launchd_for_this_job_and_reports_a_refusal() {
        let fixture = Fixture::new();
        assert!(kickstart_with(&fixture.plan, &fixture.runner(true)));
        assert_eq!(fixture.calls(), ["kickstart gui/501/dev.aethyme.mcp-hub"]);
        let refuse = |_: &[String]| -> io::Result<Observation> { Ok(Observation::Refused) };
        assert!(!kickstart_with(&fixture.plan, &refuse));
        let unknown = |_: &[String]| -> io::Result<Observation> { Ok(Observation::Unknown) };
        assert!(!kickstart_with(&fixture.plan, &unknown));
    }
}
