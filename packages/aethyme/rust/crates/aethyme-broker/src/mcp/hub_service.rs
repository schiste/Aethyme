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
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::scheduled_service::{executable, invalid, text, xml};

/// The launchd label, and the unit's file stem.
pub const LABEL: &str = "dev.aethyme.mcp-hub";
/// The status schema.
pub const SCHEMA: &str = "aethyme.mcp-hub-service/v1";
const UNIT_DIRECTORY: &str = "Library/LaunchAgents";
const MAX_UNIT_BYTES: u64 = 64 * 1024;

/// Everything the unit file is rendered from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub home: PathBuf,
    pub uid: u32,
    pub executable: PathBuf,
    pub directory: PathBuf,
    pub unit_path: PathBuf,
    pub log: PathBuf,
    pub environment: Vec<(String, String)>,
}

/// What launchd answered to one `launchctl` call.
#[cfg(any(target_os = "macos", test))]
pub(crate) use crate::scheduled_service::launchd::Observation;

/// One `launchctl` call; the real one on macOS, a recorder in tests.
#[cfg(any(target_os = "macos", test))]
pub(crate) type Runner<'a> = &'a dyn Fn(&[String]) -> io::Result<Observation>;

/// The plan for this user, executable and hub directory.
pub fn plan(
    home: &Path,
    uid: u32,
    executable_path: &Path,
    directory: &Path,
    environment: &[(OsString, OsString)],
) -> io::Result<Plan> {
    if uid == 0 || !home.is_absolute() {
        return Err(invalid(
            "the hub service needs a non-root user and an absolute HOME",
        ));
    }
    let executable = executable(executable_path)?;
    if !directory.is_absolute() {
        return Err(invalid("the hub directory must be an absolute path"));
    }
    let mut environment: Vec<(String, String)> = environment
        .iter()
        .filter_map(|(name, value)| Some((name.to_str()?.to_string(), value.to_str()?.to_string())))
        .collect();
    environment.sort();
    environment.dedup_by(|a, b| a.0 == b.0);
    Ok(Plan {
        unit_path: home.join(UNIT_DIRECTORY).join(format!("{LABEL}.plist")),
        log: directory.join("service.log"),
        home: home.to_path_buf(),
        uid,
        executable,
        directory: directory.to_path_buf(),
        environment,
    })
}

/// The unit file text.
pub fn render_unit(plan: &Plan) -> io::Result<String> {
    let mut environment = String::new();
    for (name, value) in &plan.environment {
        environment.push_str(&format!(
            "    <key>{}</key>\n    <string>{}</string>\n",
            xml(name)?,
            xml(value)?
        ));
    }
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n<dict>\n\
  <key>Label</key>\n  <string>{LABEL}</string>\n\
{program}\
  <key>WorkingDirectory</key>\n  <string>{dir}</string>\n\
  <key>EnvironmentVariables</key>\n  <dict>\n{environment}  </dict>\n\
  <key>RunAtLoad</key>\n  <false/>\n\
  <key>KeepAlive</key>\n  <dict>\n    <key>SuccessfulExit</key>\n    <false/>\n  </dict>\n\
  <key>ThrottleInterval</key>\n  <integer>5</integer>\n\
  <key>StandardOutPath</key>\n  <string>/dev/null</string>\n\
  <key>StandardErrorPath</key>\n  <string>{log}</string>\n\
</dict>\n</plist>\n",
        program = program_block(plan)?,
        dir = xml(text(&plan.directory)?)?,
        log = xml(text(&plan.log)?)?,
    ))
}

/// The `ProgramArguments` entry: which binary serves which directory.
fn program_block(plan: &Plan) -> io::Result<String> {
    Ok(format!(
        "  <key>ProgramArguments</key>\n  <array>\n    <string>{}</string>\n    <string>mcp</string>\n    <string>hub</string>\n    <string>serve</string>\n    <string>{}</string>\n    <string>--launchd</string>\n  </array>\n",
        xml(text(&plan.executable)?)?,
        xml(text(&plan.directory)?)?,
    ))
}

fn target(plan: &Plan) -> String {
    format!("gui/{}/{LABEL}", plan.uid)
}

fn domain(plan: &Plan) -> String {
    format!("gui/{}", plan.uid)
}

/// Whether the unit file on disk starts this binary on this directory. The
/// environment is not compared: it is whatever the installing caller had,
/// and every agent's differs.
fn unit_is_current(plan: &Plan) -> io::Result<bool> {
    Ok(
        read_unit(plan)?
            .is_some_and(|unit| unit.contains(&program_block(plan).unwrap_or_default())),
    )
}

/// Whether the unit file on disk is exactly what `plan` renders.
fn unit_is_identical(plan: &Plan) -> io::Result<bool> {
    Ok(read_unit(plan)?.is_some_and(|unit| render_unit(plan).is_ok_and(|text| text == unit)))
}

fn read_unit(plan: &Plan) -> io::Result<Option<String>> {
    let metadata = match fs::symlink_metadata(&plan.unit_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.len() > MAX_UNIT_BYTES {
        return Ok(None);
    }
    fs::read_to_string(&plan.unit_path).map(Some)
}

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

#[cfg(any(target_os = "macos", test))]
fn loaded(plan: &Plan, run: Runner<'_>) -> Option<bool> {
    match run(&["print".to_string(), target(plan)]) {
        Ok(Observation::Success) => Some(true),
        Ok(Observation::Refused) => Some(false),
        _ => None,
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn status_with(plan: &Plan, run: Runner<'_>) -> io::Result<Status> {
    let _span = crate::phase_telemetry::span("mcp_hub_service_status");
    let installed = fs::symlink_metadata(&plan.unit_path).is_ok();
    Ok(Status {
        unit_path: plan.unit_path.clone(),
        installed,
        current: installed && unit_is_current(plan)?,
        loaded: loaded(plan, run),
    })
}

/// Write the unit and bootstrap it, replacing a loaded older one. Returns
/// whether it was already current and loaded (nothing changed).
#[cfg(any(target_os = "macos", test))]
pub(crate) fn install_with(plan: &Plan, run: Runner<'_>) -> io::Result<bool> {
    use std::io::Write as _;
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    let _span = crate::phase_telemetry::span("mcp_hub_service_install");
    if unit_is_identical(plan)? && loaded(plan, run) == Some(true) {
        return Ok(true);
    }
    let unit_directory = plan
        .unit_path
        .parent()
        .ok_or_else(|| invalid("the unit path has no directory"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(unit_directory)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&plan.directory)?;
    let partial = unit_directory.join(format!(".{LABEL}.plist.partial"));
    {
        let mut file = fs::File::create(&partial)?;
        file.write_all(render_unit(plan)?.as_bytes())?;
        file.set_permissions(fs::Permissions::from_mode(0o644))?;
        file.sync_all()?;
    }
    fs::rename(&partial, &plan.unit_path)?;
    if loaded(plan, run) == Some(true) {
        // A loaded job keeps its old definition until it is booted out.
        run(&["bootout".to_string(), target(plan)])?;
    }
    match run(&[
        "bootstrap".to_string(),
        domain(plan),
        text(&plan.unit_path)?.to_string(),
    ])? {
        Observation::Success => Ok(false),
        Observation::Refused => Err(invalid(
            "launchd refused to bootstrap the unit; run `launchctl print gui/<uid>` to see why",
        )),
        Observation::Unknown => Err(invalid(
            "launchd did not answer the bootstrap in time; run `status` to see where it stands",
        )),
    }
}

/// Boot the agent out and remove its unit. Returns whether anything was
/// there.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn uninstall_with(plan: &Plan, run: Runner<'_>) -> io::Result<bool> {
    let _span = crate::phase_telemetry::span("mcp_hub_service_uninstall");
    let was_loaded = loaded(plan, run) == Some(true);
    if was_loaded {
        match run(&["bootout".to_string(), target(plan)])? {
            Observation::Success => {}
            _ => {
                return Err(invalid(
                    "launchd did not boot the agent out; the unit file is left in place",
                ));
            }
        }
    }
    let existed = match fs::remove_file(&plan.unit_path) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    Ok(was_loaded || existed)
}

/// Whether an installed unit starts this binary on `directory`, read from the
/// unit file alone (no `launchctl`). `connect` asks this on every attach, so
/// it must stay cheap; whether launchd has the job loaded is learned only
/// when nobody answers on the socket and `kickstart` is tried.
#[cfg(target_os = "macos")]
pub(crate) fn service_ready(directory: &Path) -> bool {
    let _span = crate::phase_telemetry::span("mcp_hub_service_ready");
    current_plan(directory)
        .and_then(|plan| unit_is_current(&plan))
        .unwrap_or(false)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn service_ready(_directory: &Path) -> bool {
    false
}

/// Start the launchd agent's hub: `launchctl kickstart`, which refuses when
/// the job is not bootstrapped. Whether the hub then answers is up to the
/// caller's wait.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn kickstart_with(plan: &Plan, run: Runner<'_>) -> bool {
    let _span = crate::phase_telemetry::span("mcp_hub_service_kickstart");
    matches!(
        run(&["kickstart".to_string(), target(plan)]),
        Ok(Observation::Success)
    )
}

#[cfg(target_os = "macos")]
pub(crate) fn start(directory: &Path) -> bool {
    current_plan(directory)
        .map(|plan| kickstart_with(&plan, &crate::scheduled_service::launchd::launchctl))
        .unwrap_or(false)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn start(_directory: &Path) -> bool {
    false
}

fn current_plan(directory: &Path) -> io::Result<Plan> {
    // SAFETY: getuid takes no arguments and cannot fail.
    let uid = unsafe { libc::getuid() };
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| invalid("HOME is not set"))?;
    let executable = std::env::current_exe()?.canonicalize()?;
    plan(
        &home,
        uid,
        &executable,
        directory,
        &super::hub_client::hub_environment(),
    )
}

#[cfg(target_os = "macos")]
fn directory_for_cli() -> io::Result<PathBuf> {
    super::hub_client::hub_directory()
        .ok_or_else(|| invalid("the host state directory is unusable"))
}

/// `aethyme mcp hub service install|uninstall|status [--json]`.
pub fn run(args: &[String]) -> u8 {
    let json_output = args.iter().any(|arg| arg == "--json");
    let action = args.iter().find(|arg| !arg.starts_with("--"));
    #[cfg(target_os = "macos")]
    {
        use crate::exit_status;
        let run = &crate::scheduled_service::launchd::launchctl;
        let fail = |message: String| -> u8 {
            if json_output {
                println!("{}", json!({"schema": SCHEMA, "error": message}));
            } else {
                eprintln!("aethyme mcp hub service: {message}");
            }
            exit_status::ENVIRONMENT
        };
        let plan = match directory_for_cli().and_then(|directory| current_plan(&directory)) {
            Ok(plan) => plan,
            Err(error) => return fail(error.to_string()),
        };
        match action.map(String::as_str) {
            Some("install") => match install_with(&plan, run) {
                Ok(unchanged) => {
                    let note = if unchanged {
                        "already installed"
                    } else {
                        "installed"
                    };
                    if json_output {
                        println!(
                            "{}",
                            json!({"schema": SCHEMA, "label": LABEL, "result": note, "unit_path": plan.unit_path})
                        );
                    } else {
                        println!(
                            "mcp hub service: {note} ({}); the next shared `connect` starts the hub through launchd",
                            plan.unit_path.display()
                        );
                    }
                    exit_status::SUCCESS
                }
                Err(error) => fail(error.to_string()),
            },
            Some("uninstall") => match uninstall_with(&plan, run) {
                Ok(existed) => {
                    let note = if existed { "removed" } else { "not installed" };
                    if json_output {
                        println!(
                            "{}",
                            json!({"schema": SCHEMA, "label": LABEL, "result": note})
                        );
                    } else {
                        println!("mcp hub service: {note}");
                    }
                    exit_status::SUCCESS
                }
                Err(error) => fail(error.to_string()),
            },
            Some("status") => match status_with(&plan, run) {
                Ok(status) => {
                    let hub = super::hub_client::query_status();
                    if json_output {
                        println!("{}", status.to_json(hub.as_ref()));
                    } else {
                        let loaded = match status.loaded {
                            Some(true) => "loaded",
                            Some(false) => "not loaded",
                            None => "launchd did not answer",
                        };
                        println!(
                            "mcp hub service: {}, {}, {loaded}; hub {}",
                            if status.installed {
                                "installed"
                            } else {
                                "not installed"
                            },
                            if status.installed && !status.current {
                                "from another build or environment (connect ignores it; run install again)"
                            } else {
                                "current"
                            },
                            hub.as_ref()
                                .map_or("not running".to_string(), |hub| format!(
                                    "running (pid {})",
                                    hub.get("pid").and_then(Value::as_u64).unwrap_or(0)
                                )),
                        );
                    }
                    exit_status::SUCCESS
                }
                Err(error) => fail(error.to_string()),
            },
            _ => {
                eprintln!("aethyme mcp hub service: use install, uninstall or status [--json]");
                exit_status::USAGE
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _unused = (json_output, action);
        eprintln!("aethyme mcp hub service: launchd agents exist only on macOS");
        crate::exit_status::ENVIRONMENT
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
