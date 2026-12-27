//! Admitting and recovering a run.

use super::*;

impl Run {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn admit(
        policy: &ResourcePolicy,
        store: &CollaborationStore,
        owner: &ControllerOwner,
        execution: &ExecutionSnapshot,
        attempt: &Attempt,
        run: String,
        endpoint: String,
        envelope: Envelope,
    ) -> Result<Self, ResourceError> {
        let _authority = target::authorize(store, owner)?;
        if policy.runtime != execution.spec().profile.runtime_profile
            || !safe_run(&run)
            || policy.host_floor_bytes == 0
            || policy.daemon_floor_bytes == 0
            || !policy.host_state.is_absolute()
        {
            return Err(ResourceError::Stale);
        }
        private_directory(&policy.temporary_root)?;
        let parent = policy.host_state.parent().ok_or(ResourceError::Stale)?;
        private_directory(parent)?;
        let parent = parent.canonicalize()?;
        let project = store.project_dir().canonicalize()?;
        if parent.starts_with(&project)
            || policy.temporary_root.canonicalize()?.starts_with(&project)
        {
            return Err(ResourceError::Stale);
        }
        if let Ok(meta) = std::fs::symlink_metadata(&policy.host_state) {
            if !meta.is_file() || meta.file_type().is_symlink() {
                return Err(ResourceError::Stale);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.nlink() != 1 {
                    return Err(ResourceError::Stale);
                }
            }
        }
        let root = parent.join("local-execution-journal");
        create_private_directory(&root)?;
        let units = envelope.units()?;
        budget::authorize_execution(store, owner, attempt, execution, units)?;
        host_floor(policy, store, envelope)?;
        let claim = ObjectDigest::of(
            format!(
                "{}:{}:{}",
                owner.authority_epoch().as_str(),
                attempt.reservation(),
                attempt.number()
            )
            .as_bytes(),
        )
        .hex();
        let claim_lock = lock(&root, &claim)?;
        let claim_path = root.join(format!("{claim}.claim"));
        if claim_path.exists() {
            return Err(ResourceError::Stale);
        }
        let lock = lock(&root, &run)?;
        if root.join(format!("{run}.json")).exists() {
            return Err(ResourceError::Stale);
        }
        let mut coordinator = HostResourceCoordinator::open(&policy.host_state)?;
        let request = request(policy, store, &run, envelope)?;
        let mut journal = Journal {
            schema: 1,
            run,
            runtime: policy.runtime.clone(),
            daemon: policy.daemon.clone(),
            endpoint,
            execution: execution.id().to_string(),
            reservation: attempt.reservation().to_string(),
            attempt: attempt.number(),
            epoch: owner.authority_epoch().as_str().into(),
            envelope,
            request,
            grant: None,
            objects: vec![],
            cleaned: false,
            settled: false,
        };
        // Intent precedes the atomic coordinator acquisition. A crash before
        // saving the grant is recoverable by the same exact request, not retry
        // of a Docker side effect.
        save(&root, &journal)?;
        let mut claim_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&claim_path)?;
        claim_file.write_all(journal.run.as_bytes())?;
        claim_file.sync_all()?;
        File::open(&root)?.sync_all()?;
        drop(claim_lock);
        // The same exact request on every attempt, so the journal's recovery
        // contract holds; a short queued wait lets an earlier waiter that
        // reserved free capacity take its turn first instead of failing this.
        let grant = coordinator.acquire_with_wait(
            &journal.request,
            crate::resources::BRIEF_ACQUIRE_QUEUE_WAIT,
            |_| {},
        )?;
        journal.grant = Some(grant);
        save(&root, &journal)?;
        Ok(Self {
            root,
            _lock: lock,
            coordinator,
            journal,
            units,
        })
    }

    pub(crate) fn recover(policy: &ResourcePolicy, run: &str) -> Result<Self, ResourceError> {
        let root = policy
            .host_state
            .parent()
            .ok_or(ResourceError::Stale)?
            .join("local-execution-journal");
        private_directory(&root)?;
        let lock = lock(&root, run)?;
        let path = root.join(format!("{run}.json"));
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(path)?;
        if file.metadata()?.len() > 1024 * 1024 {
            return Err(ResourceError::Stale);
        }
        let mut journal: Journal = serde_json::from_reader(file)?;
        if journal.schema != 1
            || journal.run != run
            || journal.daemon != policy.daemon
            || journal.request.run_id != run
            || journal.request.request_id != format!("local-exec:{run}")
            || journal.request.holder_pid.is_some()
        {
            return Err(ResourceError::Stale);
        }
        for object in &journal.objects {
            if !object.name.starts_with(&format!("aethyme-{run}-"))
                || !(object.generation == run || object.generation.starts_with(&format!("{run}-")))
            {
                return Err(ResourceError::Stale);
            }
        }
        let coordinator = HostResourceCoordinator::open(&policy.host_state)?;
        if journal.grant.is_none() {
            // No Docker action is allowed before the acquired grant is durable.
            if !journal.objects.is_empty() {
                return Err(ResourceError::Stale);
            }
            journal.grant = coordinator.recover_request(&journal.request)?;
            save(&root, &journal)?;
        }
        Ok(Self {
            root,
            _lock: lock,
            coordinator,
            units: journal.envelope.units()?,
            journal,
        })
    }
}
