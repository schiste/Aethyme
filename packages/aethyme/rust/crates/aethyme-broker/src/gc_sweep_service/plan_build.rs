//! Building a plan from the installed runtime.

use super::*;

impl Plan {
    pub(super) fn from_runtime(
        repository: &Path,
        repository_uuid: &str,
        home: &Path,
        uid: u32,
        runtime: &RuntimePair,
    ) -> io::Result<Self> {
        crate::store::repository_identity::validate_uuid_v4(repository_uuid)
            .map_err(io::Error::other)?;
        if uid == 0 {
            return Err(invalid("GC sweep service requires a non-root user"));
        }
        let repository = absolute_directory(repository)?;
        let home = absolute_directory(home)?;
        let directory = home.join(SERVICE_DIRECTORY).join(repository_uuid);
        let receipt_path = directory.join("last-pass.json");
        let label = format!("com.aethyme.gc-sweep.{repository_uuid}");
        let unit_path = home.join(UNIT_DIRECTORY).join(format!("{label}.plist"));
        let mut plan = Self {
            schema: PLAN_SCHEMA.to_string(),
            repository_uuid: repository_uuid.to_string(),
            repository,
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
            directory,
            receipt_path,
            label,
            unit_path,
            interval_seconds: SERVICE_INTERVAL_SECONDS,
            generation: String::new(),
            unit: String::new(),
            digest: String::new(),
        };
        plan.generation = generation(&plan)?;
        plan.unit = render_unit(&plan)?;
        plan.digest = digest(&serde_json::to_vec(&plan).map_err(io::Error::other)?);
        Ok(plan)
    }
}

pub(super) fn generation(plan: &Plan) -> io::Result<String> {
    #[derive(Serialize)]
    struct Identity<'a> {
        schema: &'a str,
        repository_uuid: &'a str,
        repository: &'a Path,
        home: &'a Path,
        uid: u32,
        managed_root: &'a Path,
        version_directory: &'a Path,
        runtime_version: &'a str,
        runtime_build_identity: &'a str,
        router: &'a Path,
        engine: &'a Path,
        router_sha256: &'a str,
        engine_sha256: &'a str,
        directory: &'a Path,
        receipt_path: &'a Path,
        label: &'a str,
        unit_path: &'a Path,
        interval_seconds: u64,
    }
    let identity = Identity {
        schema: &plan.schema,
        repository_uuid: &plan.repository_uuid,
        repository: &plan.repository,
        home: &plan.home,
        uid: plan.uid,
        managed_root: &plan.managed_root,
        version_directory: &plan.version_directory,
        runtime_version: &plan.runtime_version,
        runtime_build_identity: &plan.runtime_build_identity,
        router: &plan.router,
        engine: &plan.engine,
        router_sha256: &plan.router_sha256,
        engine_sha256: &plan.engine_sha256,
        directory: &plan.directory,
        receipt_path: &plan.receipt_path,
        label: &plan.label,
        unit_path: &plan.unit_path,
        interval_seconds: plan.interval_seconds,
    };
    serde_json::to_vec(&identity)
        .map(|bytes| digest(&bytes))
        .map_err(io::Error::other)
}
