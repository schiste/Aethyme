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

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::gc_sweep_service::RuntimePair;
use crate::scheduled_service::launchd::{LabelState, Observation};
use crate::scheduled_service::{absolute_directory, digest, executable, invalid, text, xml};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub schema: String,
    pub home: PathBuf,
    pub uid: u32,
    pub managed_root: PathBuf,
    pub version_directory: PathBuf,
    pub runtime_version: String,
    pub runtime_build_identity: String,
    pub router: PathBuf,
    pub engine: PathBuf,
    pub router_sha256: String,
    pub engine_sha256: String,
    pub directory: PathBuf,
    pub label: String,
    pub unit_path: PathBuf,
    pub interval_seconds: u64,
    pub generation: String,
    pub unit: String,
    pub digest: String,
}

fn runtime_of(plan: &Plan) -> RuntimePair {
    RuntimePair {
        managed_root: plan.managed_root.clone(),
        version_directory: plan.version_directory.clone(),
        runtime_version: plan.runtime_version.clone(),
        runtime_build_identity: plan.runtime_build_identity.clone(),
        router: plan.router.clone(),
        engine: plan.engine.clone(),
        router_sha256: plan.router_sha256.clone(),
        engine_sha256: plan.engine_sha256.clone(),
    }
}

impl Plan {
    /// The plan for `home`, `uid` and a verified runtime pair. The
    /// generation hashes every input (with generation, unit and digest
    /// empty); the digest hashes the whole plan with only the digest empty.
    pub fn from_runtime(home: &Path, uid: u32, runtime: &RuntimePair) -> io::Result<Self> {
        if uid == 0 {
            return Err(invalid("the host janitor service requires a non-root user"));
        }
        let home = absolute_directory(home)?;
        let mut plan = Self {
            schema: PLAN_SCHEMA.into(),
            directory: home.join(SERVICE_DIRECTORY),
            unit_path: home.join(UNIT_DIRECTORY).join(format!("{LABEL}.plist")),
            home,
            uid,
            managed_root: runtime.managed_root.clone(),
            version_directory: runtime.version_directory.clone(),
            runtime_version: runtime.runtime_version.clone(),
            runtime_build_identity: runtime.runtime_build_identity.clone(),
            router: runtime.router.clone(),
            engine: runtime.engine.clone(),
            router_sha256: runtime.router_sha256.clone(),
            engine_sha256: runtime.engine_sha256.clone(),
            label: LABEL.into(),
            interval_seconds: INTERVAL_SECONDS,
            generation: String::new(),
            unit: String::new(),
            digest: String::new(),
        };
        plan.generation = digest(&serde_json::to_vec(&plan).map_err(io::Error::other)?);
        plan.unit = render_unit(&plan)?;
        plan.digest = digest(&serde_json::to_vec(&plan).map_err(io::Error::other)?);
        Ok(plan)
    }
}

pub fn render_unit(plan: &Plan) -> io::Result<String> {
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\"><dict>\n\
<key>Label</key><string>{label}</string>\n\
<key>ProgramArguments</key><array><string>{router}</string><string>storage</string><string>janitor</string><string>run</string><string>--scheduled</string><string>--json</string></array>\n\
<key>WorkingDirectory</key><string>{home}</string>\n\
<key>EnvironmentVariables</key><dict><key>HOME</key><string>{home}</string><key>{ENV_GENERATION}</key><string>{generation}</string></dict>\n\
<key>StartInterval</key><integer>{interval}</integer>\n\
<key>RunAtLoad</key><false/>\n\
<key>Nice</key><integer>10</integer>\n\
<key>LowPriorityIO</key><true/>\n\
<key>ProcessType</key><string>Background</string>\n\
<key>StandardOutPath</key><string>/dev/null</string>\n\
<key>StandardErrorPath</key><string>/dev/null</string>\n\
</dict></plist>\n",
        label = xml(&plan.label)?,
        router = xml(text(&plan.router)?)?,
        home = xml(text(&plan.home)?)?,
        generation = xml(&plan.generation)?,
        interval = plan.interval_seconds,
    ))
}

fn uid() -> u32 {
    // SAFETY: geteuid has no preconditions and reads this process's effective user ID.
    unsafe { libc::geteuid() }
}

fn home() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| invalid("HOME is required for the per-user janitor service"))?;
    absolute_directory(&home)
}

/// The plan for the running installer-managed runtime.
pub fn current_plan() -> io::Result<Plan> {
    let runtime =
        crate::gc_sweep_service::runtime_pair(&std::env::current_exe()?).map_err(|error| {
            invalid(format!(
                "the host janitor service runs only from an installer-managed release \
             (install one, then `aethyme update`): {error}"
            ))
        })?;
    Plan::from_runtime(&home()?, uid(), &runtime)
}

fn valid_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// An installed plan is authority only when it re-derives exactly.
fn validate(plan: &Plan, bytes: &[u8], home: &Path, uid: u32) -> io::Result<()> {
    if plan.schema != PLAN_SCHEMA
        || plan.home != home
        || plan.uid != uid
        || plan.label != LABEL
        || plan.directory != home.join(SERVICE_DIRECTORY)
        || plan.unit_path != home.join(UNIT_DIRECTORY).join(format!("{LABEL}.plist"))
        || plan.interval_seconds != INTERVAL_SECONDS
        || !valid_hex(&plan.generation)
        || !valid_hex(&plan.digest)
    {
        return Err(invalid(
            "installed janitor service plan does not match this user",
        ));
    }
    let rebuilt = Plan::from_runtime(home, uid, &runtime_of(plan))?;
    if rebuilt != *plan || serde_json::to_vec(plan).map_err(io::Error::other)? != bytes {
        return Err(invalid(
            "installed janitor service plan, unit or digest changed",
        ));
    }
    Ok(())
}

/// The installed plan and its bytes; `None` when nothing is installed.
pub fn load(home: &Path, uid: u32) -> io::Result<Option<(Plan, Vec<u8>)>> {
    let directory = home.join(SERVICE_DIRECTORY);
    match std::fs::symlink_metadata(directory.join(PLAN_FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        _ => {}
    }
    crate::pr_watch_service_install::lifecycle::check_directories(home, &directory, uid, true)?;
    let bytes =
        crate::pr_watch_service_install::lifecycle::checked_file(&directory.join(PLAN_FILE), uid)?;
    let plan: Plan = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    validate(&plan, &bytes, home, uid)?;
    match crate::pr_watch_service_install::existing(&plan.unit_path, uid)? {
        Some((unit, _)) if unit == plan.unit.as_bytes() => {}
        Some(_) => return Err(invalid("installed janitor service unit changed")),
        None => return Err(invalid("installed janitor service unit is missing")),
    }
    Ok(Some((plan, bytes)))
}

/// Publish exactly the plan's files (no replacement, no activation).
pub fn install_files(plan: &Plan) -> io::Result<Vec<PathBuf>> {
    let bytes = serde_json::to_vec(plan).map_err(io::Error::other)?;
    crate::pr_watch_service_install::install_exact_files(
        &plan.home,
        &plan.directory,
        &plan.unit_path,
        plan.uid,
        &[(PLAN_FILE, bytes.as_slice())],
        plan.unit.as_bytes(),
    )
}

fn remove_exact(path: &Path, bytes: &[u8], uid: u32) -> io::Result<()> {
    match crate::pr_watch_service_install::existing(path, uid)? {
        Some((current, _)) if current == bytes => std::fs::remove_file(path),
        Some(_) => Err(invalid(
            "a janitor service file changed; refusing to remove it",
        )),
        None => Ok(()),
    }
}

fn remove_installed(plan: &Plan, plan_bytes: &[u8]) -> io::Result<()> {
    remove_exact(&plan.unit_path, plan.unit.as_bytes(), plan.uid)?;
    remove_exact(&plan.directory.join(PLAN_FILE), plan_bytes, plan.uid)?;
    match std::fs::remove_file(plan.directory.join(CONTROL_FILE)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    std::fs::File::open(&plan.directory)?.sync_all()
}

#[cfg(target_os = "macos")]
fn label_state(uid: u32, label: &str) -> LabelState {
    crate::scheduled_service::launchd::label_state(uid, label).unwrap_or(LabelState::Unknown)
}

#[cfg(not(target_os = "macos"))]
fn label_state(_uid: u32, _label: &str) -> LabelState {
    LabelState::Unknown
}

#[cfg(target_os = "macos")]
fn launchctl(args: &[String]) -> io::Result<Observation> {
    crate::scheduled_service::launchd::launchctl(args)
}

#[cfg(not(target_os = "macos"))]
fn launchctl(_args: &[String]) -> io::Result<Observation> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "launchd services exist only on macOS",
    ))
}

fn state_name(state: LabelState) -> &'static str {
    match state {
        LabelState::Loaded => "loaded",
        LabelState::NotLoaded => "not_loaded",
        LabelState::Unknown => "unknown",
    }
}

fn observation_name(observation: &Observation) -> &'static str {
    match observation {
        Observation::Success => "acknowledged",
        Observation::Refused => "refused",
        Observation::Unknown => "unknown",
    }
}

fn bootstrap_args(plan: &Plan) -> Vec<String> {
    vec![
        "bootstrap".into(),
        format!("gui/{}", plan.uid),
        plan.unit_path.to_string_lossy().into_owned(),
    ]
}

fn bootout_args(plan: &Plan) -> Vec<String> {
    vec!["bootout".into(), format!("gui/{}/{}", plan.uid, plan.label)]
}

/// The shell-script janitor this service replaces, when it is still there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LegacyService {
    pub label: &'static str,
    pub unit_path: PathBuf,
    pub unit_present: bool,
    pub scheduler_state: &'static str,
    pub advice: String,
    pub next_action: String,
}

/// Detect the legacy LaunchAgent in `home` (`state` answers launchd).
pub fn legacy_service_in(
    home: &Path,
    uid: u32,
    state: impl FnOnce(u32, &str) -> LabelState,
) -> Option<LegacyService> {
    let unit_path = home
        .join(UNIT_DIRECTORY)
        .join(format!("{LEGACY_LABEL}.plist"));
    let unit_present = std::fs::symlink_metadata(&unit_path).is_ok();
    let loaded = state(uid, LEGACY_LABEL);
    if !unit_present && loaded != LabelState::Loaded {
        return None;
    }
    Some(LegacyService {
        label: LEGACY_LABEL,
        unit_present,
        scheduler_state: state_name(loaded),
        advice: format!(
            "the legacy disk-janitor LaunchAgent ({LEGACY_LABEL}) is still installed; it does \
             the same work every 30 minutes without the cheap tick, and unlinks old files inside \
             extracted Cargo crates (leaving crates Cargo will not re-extract). Remove it once \
             this service is active."
        ),
        next_action: format!(
            "launchctl bootout gui/{uid}/{LEGACY_LABEL}; rm {}",
            unit_path.display()
        ),
        unit_path,
    })
}

pub fn legacy_service() -> Option<LegacyService> {
    let home = home().ok()?;
    legacy_service_in(&home, uid(), label_state)
}

/// Refuse a scheduled tick that is not the installed service's: when the
/// service's generation is in the environment, the plan must load, match it
/// and name the running executable as its router. Without the variable the
/// tick is a manual run (allowed).
pub fn verify_scheduled_tick() -> io::Result<()> {
    let Some(generation) = std::env::var_os(ENV_GENERATION) else {
        return Ok(());
    };
    let home = home()?;
    let (plan, _) =
        load(&home, uid())?.ok_or_else(|| invalid("no janitor service plan is installed"))?;
    if generation.to_str() != Some(plan.generation.as_str()) {
        return Err(invalid(format!(
            "the service tick's generation is not the installed plan's; run `{REFRESH_COMMAND}`"
        )));
    }
    if executable(&std::env::current_exe()?)? != plan.router {
        return Err(invalid(
            "the service tick is not running from the plan's pinned router",
        ));
    }
    Ok(())
}

fn write_control(plan: &Plan, action: &str, outcome: &str, state: &str) -> io::Result<()> {
    let bytes = serde_json::to_vec(&json!({
        "schema": CONTROL_SCHEMA,
        "plan_digest": plan.digest,
        "generation": plan.generation,
        "action": action,
        "operation_result": outcome,
        "scheduler_state": state,
        "observed_at_unix_ms": crate::storage_ledger::now_ms(),
    }))
    .map_err(io::Error::other)?;
    let target = plan.directory.join(CONTROL_FILE);
    crate::atomic_file::with_synced_temporary(&target, &bytes, |temporary| {
        std::fs::rename(temporary, &target)
    })?;
    std::fs::File::open(&plan.directory)?.sync_all()
}

fn read_control(plan: &Plan) -> Option<Value> {
    let (bytes, _) =
        crate::pr_watch_service_install::existing(&plan.directory.join(CONTROL_FILE), plan.uid)
            .ok()??;
    serde_json::from_slice(&bytes).ok()
}

fn plan_view(plan: &Plan) -> Value {
    json!({
        "label": plan.label,
        "plan_digest": plan.digest,
        "generation": plan.generation,
        "runtime_version": plan.runtime_version,
        "router": plan.router,
        "interval_seconds": plan.interval_seconds,
        "unit_path": plan.unit_path,
        "directory": plan.directory,
    })
}

/// The service's state and the one next step, if any.
fn status(home: &Path, uid: u32) -> io::Result<Value> {
    let legacy = legacy_service_in(home, uid, label_state);
    let fresh = current_plan();
    let installed = load(home, uid);
    let state = label_state(uid, LABEL);
    let receipt =
        crate::host_state::default_host_state_dir().map(|host| super::receipt::read(&host));
    let (installed_view, next_action) = match &installed {
        Ok(None) => (
            Value::Null,
            Some(match &fresh {
                Ok(plan) => format!(
                    "aethyme storage janitor service install --confirm {}",
                    plan.digest
                ),
                Err(_) => "install an Aethyme release with the managed installer, then `aethyme update`".into(),
            }),
        ),
        Ok(Some((plan, _))) => {
            let runtime_current = crate::gc_sweep_service::runtime_pair(&plan.router)
                .is_ok_and(|runtime| runtime == runtime_of(plan));
            let stale = fresh
                .as_ref()
                .is_ok_and(|fresh| fresh.generation != plan.generation);
            let next = if !runtime_current || stale {
                Some(REFRESH_COMMAND.to_string())
            } else if state != LabelState::Loaded {
                Some(format!(
                    "aethyme storage janitor service activate --confirm {}",
                    plan.digest
                ))
            } else {
                legacy.as_ref().map(|legacy| legacy.next_action.clone())
            };
            let mut view = plan_view(plan);
            view["runtime_state"] = json!(if runtime_current { "verified" } else { "stale_or_unavailable" });
            view["control"] = read_control(plan).unwrap_or(Value::Null);
            (view, next)
        }
        Err(error) => (
            json!({"error": error.to_string()}),
            Some("inspect the janitor service files; deactivate and remove them by hand if they were edited".into()),
        ),
    };
    Ok(json!({
        "schema": CONTROL_SCHEMA,
        "action": "status",
        "label": LABEL,
        "scheduler_state": state_name(state),
        "installed": installed_view,
        "last_tick": receipt.as_ref().and_then(|receipt| receipt.last_tick.clone()),
        "last_routine_unix_ms": receipt.as_ref().and_then(|receipt| receipt.last_routine_unix_ms),
        "last_error": receipt.as_ref().and_then(|receipt| receipt.last_error.clone()),
        "legacy_service": legacy,
        "next_action": next_action,
    }))
}

fn install(confirmation: &str) -> io::Result<Value> {
    let plan = current_plan()?;
    if confirmation != plan.digest {
        return Err(invalid(
            "janitor service install requires the exact digest of the current plan \
             (`aethyme storage janitor service plan`)",
        ));
    }
    if let Some((installed, _)) = load(&plan.home, plan.uid)?
        && installed.digest != plan.digest
    {
        return Err(invalid(format!(
            "another janitor service plan is installed; run `{REFRESH_COMMAND}`"
        )));
    }
    let created = install_files(&plan)?;
    let legacy = legacy_service_in(&plan.home, plan.uid, label_state);
    Ok(json!({
        "schema": CONTROL_SCHEMA,
        "action": "install",
        "installed": plan_view(&plan),
        "created": created,
        "scheduler_state": "not_loaded",
        "legacy_service": legacy,
        "next_action": format!("aethyme storage janitor service activate --confirm {}", plan.digest),
    }))
}

fn control(home: &Path, uid: u32, action: &str, confirmation: &str) -> io::Result<Value> {
    let (plan, bytes) =
        load(home, uid)?.ok_or_else(|| invalid("no janitor service is installed"))?;
    if confirmation != plan.digest {
        return Err(invalid(
            "janitor service control requires the exact installed plan digest",
        ));
    }
    let _claim = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)?;
    if load(home, uid)?.map(|(_, current)| current) != Some(bytes.clone()) {
        return Err(invalid("the janitor service changed while claiming it"));
    }
    match action {
        "activate" | "deactivate" => {
            if action == "activate"
                && crate::gc_sweep_service::runtime_pair(&plan.router)? != runtime_of(&plan)
            {
                return Err(invalid(format!(
                    "the service's runtime is stale; run `{REFRESH_COMMAND}`"
                )));
            }
            write_control(&plan, action, "attempting", "unknown")?;
            let observation = launchctl(&if action == "activate" {
                bootstrap_args(&plan)
            } else {
                bootout_args(&plan)
            })?;
            let state = match (action, &observation) {
                ("activate", Observation::Success) => "loaded",
                ("deactivate", Observation::Success) => "not_loaded",
                _ => "unknown",
            };
            write_control(&plan, action, observation_name(&observation), state)?;
            Ok(json!({
                "schema": CONTROL_SCHEMA,
                "action": action,
                "plan_digest": plan.digest,
                "operation_result": observation_name(&observation),
                "scheduler_state": state,
                "legacy_service": legacy_service_in(home, uid, label_state),
            }))
        }
        "uninstall" => {
            if label_state(uid, &plan.label) != LabelState::NotLoaded {
                return Err(invalid(
                    "janitor service uninstall requires launchd to report it not loaded; deactivate it first",
                ));
            }
            remove_installed(&plan, &bytes)?;
            Ok(json!({
                "schema": CONTROL_SCHEMA,
                "action": "uninstall",
                "plan_digest": plan.digest,
                "installed_files_removed": true,
            }))
        }
        _ => Err(invalid("unknown janitor service control")),
    }
}

/// Rebind an installed service to `fresh`: unload it if loaded, replace the
/// exact old files with the new plan's, reload it if it was loaded.
fn rebind(plan: &Plan, bytes: &[u8], fresh: &Plan) -> io::Result<Value> {
    if fresh.generation == plan.generation {
        return Ok(json!({"refreshed": false, "reason": "current", "plan_digest": plan.digest}));
    }
    let claim = crate::pr_watch_service_install::claim_installer(&plan.directory, plan.uid)?;
    let was_loaded = label_state(plan.uid, &plan.label) == LabelState::Loaded;
    if was_loaded && launchctl(&bootout_args(plan))? != Observation::Success {
        return Err(invalid(
            "could not unload the janitor service to refresh it",
        ));
    }
    remove_installed(plan, bytes)?;
    let fresh_bytes = serde_json::to_vec(fresh).map_err(io::Error::other)?;
    crate::pr_watch_service_install::install_exact_files_claimed(
        &fresh.home,
        &fresh.directory,
        &fresh.unit_path,
        fresh.uid,
        &[(PLAN_FILE, fresh_bytes.as_slice())],
        fresh.unit.as_bytes(),
        &claim,
    )?;
    let reloaded = if was_loaded {
        let observation = launchctl(&bootstrap_args(fresh))?;
        write_control(
            fresh,
            "activate",
            observation_name(&observation),
            if observation == Observation::Success {
                "loaded"
            } else {
                "unknown"
            },
        )?;
        Some(observation_name(&observation))
    } else {
        None
    };
    Ok(json!({
        "refreshed": true,
        "previous_digest": plan.digest,
        "plan_digest": fresh.digest,
        "runtime_version": fresh.runtime_version,
        "reloaded": reloaded,
    }))
}

fn refresh(home: &Path, uid: u32) -> io::Result<Value> {
    let Some((plan, bytes)) = load(home, uid)? else {
        return Ok(json!({"refreshed": false, "reason": "not_installed"}));
    };
    rebind(&plan, &bytes, &current_plan()?)
}

/// After `aethyme update` selected `new_router`: rebind an installed service
/// of this installation. Returns the bundle cleanup must keep (the old one,
/// when the rebind failed) and the outcome. Never fails the update.
/// Only the macOS update path calls it; a unix test build compiles it unused.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn refresh_for_update(
    managed_root: &Path,
    new_router: &Path,
) -> (Vec<std::ffi::OsString>, Option<Value>) {
    let _span = crate::phase_telemetry::span("host_janitor_service_refresh_for_update");
    let Ok(home) = home() else {
        return (Vec::new(), None);
    };
    let uid = uid();
    let installed = match load(&home, uid) {
        Ok(Some(installed)) => installed,
        Ok(None) => return (Vec::new(), None),
        Err(error) => {
            return (
                Vec::new(),
                Some(json!({"service": LABEL, "refreshed": false, "error": error.to_string()})),
            );
        }
    };
    let (plan, bytes) = installed;
    if plan.managed_root != managed_root {
        return (Vec::new(), None);
    }
    let outcome = crate::gc_sweep_service::runtime_pair(new_router)
        .and_then(|runtime| Plan::from_runtime(&home, uid, &runtime))
        .and_then(|fresh| rebind(&plan, &bytes, &fresh));
    match outcome {
        Ok(mut value) => {
            value["service"] = json!(LABEL);
            (Vec::new(), Some(value))
        }
        Err(error) => (
            plan.version_directory
                .file_name()
                .map(|name| vec![name.to_os_string()])
                .unwrap_or_default(),
            Some(json!({
                "service": LABEL,
                "refreshed": false,
                "error": error.to_string(),
                "next_action": REFRESH_COMMAND,
            })),
        ),
    }
}

/// `aethyme storage janitor service ...`
pub fn cli(args: &[String]) -> u8 {
    let json_output = args.iter().any(|arg| arg == "--json");
    let confirmation = args
        .iter()
        .position(|arg| arg == "--confirm")
        .and_then(|index| args.get(index + 1))
        .map(String::as_str);
    let result = (|| -> io::Result<Value> {
        let home = home()?;
        let uid = uid();
        match args.first().map(String::as_str) {
            Some("plan") => {
                let plan = current_plan()?;
                Ok(json!({
                    "schema": PLAN_SCHEMA,
                    "action": "plan",
                    "plan": plan,
                    "legacy_service": legacy_service_in(&home, uid, label_state),
                    "next_action": format!("aethyme storage janitor service install --confirm {}", plan.digest),
                }))
            }
            Some("status") => status(&home, uid),
            Some("install") => {
                install(confirmation.ok_or_else(|| invalid("install needs --confirm <digest>"))?)
            }
            Some(action @ ("activate" | "deactivate" | "uninstall")) => control(
                &home,
                uid,
                action,
                confirmation.ok_or_else(|| invalid("this action needs --confirm <digest>"))?,
            ),
            Some("refresh") => refresh(&home, uid),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "usage: aethyme storage janitor service plan|status|install|activate|deactivate|uninstall|refresh",
            )),
        }
    })();
    match result {
        Ok(value) => {
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).unwrap_or_default()
                );
            } else {
                print_human(&value);
            }
            crate::exit_status::SUCCESS
        }
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
            eprintln!("Error: {error}");
            crate::exit_status::USAGE
        }
        Err(error) => {
            eprintln!("Error: {error}");
            crate::exit_status::REFUSED
        }
    }
}

fn print_human(value: &Value) {
    let field = |name: &str| value.get(name).and_then(Value::as_str);
    if let Some(action) = field("action") {
        println!("janitor service {action}");
    }
    for name in ["scheduler_state", "operation_result"] {
        if let Some(state) = field(name) {
            println!("  {name}: {state}");
        }
    }
    let plan = value.get("plan").or_else(|| value.get("installed"));
    if let Some(digest) = plan
        .and_then(|plan| plan.get("plan_digest").or_else(|| plan.get("digest")))
        .and_then(Value::as_str)
    {
        println!("  plan digest: {digest}");
    }
    if let Some(legacy) = value
        .get("legacy_service")
        .and_then(|legacy| legacy.get("advice"))
    {
        println!("Warning: {}", legacy.as_str().unwrap_or_default());
    }
    if let Some(next) = field("next_action") {
        println!("next: {next}");
    }
}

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
