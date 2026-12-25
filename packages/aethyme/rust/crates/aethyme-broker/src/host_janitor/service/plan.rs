//! The plan of the scheduled janitor service.

use super::*;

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

pub(super) fn runtime_of(plan: &Plan) -> RuntimePair {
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
