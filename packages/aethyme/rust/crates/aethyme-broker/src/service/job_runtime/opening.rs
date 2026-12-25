//! Opening the job runtime and its store.

use super::*;

impl JobRuntime {
    pub(crate) fn open(server: &Server, repository: &Path) -> io::Result<Arc<Self>> {
        Self::open_with_planner(server, repository, Arc::new(plan))
    }

    pub(super) fn open_with_planner(
        server: &Server,
        path: &Path,
        planner: Arc<Planner>,
    ) -> io::Result<Arc<Self>> {
        let directory = server.runtime_directory()?;
        let (repository, _) = Repository::open(path)?;
        let context_path = directory.path().join(CONTEXT);
        let database_path = directory.path().join(DATABASE);
        let live_volumes = live_context_volumes(&directory, &repository);
        let previous = match private_file(&context_path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(65537).read_to_end(&mut bytes)?;
                if bytes.len() > 65536 {
                    return Err(io::Error::other("oversized service job context"));
                }
                let context: Context = serde_json::from_slice(&bytes)?;
                if context.schema_version != 1
                    || context.worker_generation.len() != 32
                    || !context
                        .worker_generation
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit())
                {
                    return Err(ContextRefusal::identity(
                        "the context schema version is unsupported or its worker generation is malformed",
                    )
                    .into_error());
                }
                let live_database = identity(&private_file(&database_path)?.metadata()?);
                let saved_volumes = read_context_volumes(directory.path(), &bytes);
                match context_identity_decision(
                    &context,
                    saved_volumes.as_ref(),
                    directory.identity(),
                    &repository,
                    live_database,
                    &live_volumes,
                ) {
                    Ok(None) => {}
                    // The service runs outside the CLI's per-command metric
                    // recorder, so the acceptance is reported on stderr, the
                    // service's diagnostic channel; a refusal is the returned
                    // error.
                    Ok(Some(rule)) => eprintln!(
                        "[coordination] service job context re-proved by volume UUID \
                         (rule {rule}): {}",
                        directory.path().display()
                    ),
                    Err(refusal) => return Err(refusal.into_error()),
                }
                Some(context)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // A crash before context publication cannot have accepted a
                // request. Preserve any leftover database for explicit review.
                let file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(&database_path)?;
                file.sync_all()?;
                None
            }
            Err(error) => return Err(error),
        };
        for suffix in ["-wal", "-shm", "-journal"] {
            let sidecar = directory.path().join(format!("{DATABASE}{suffix}"));
            match private_file(&sidecar) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        let database = identity(&private_file(&database_path)?.metadata()?);
        let mut store = JobStore::open_private(&database_path).map_err(other)?;
        directory.validate()?;
        if identity(&named_private_file(&database_path)?) != database {
            return Err(io::Error::other("service job database changed during open"));
        }
        // The retained directory capability holds the exact permanent lock;
        // context matching above refuses replacement of that lock or directory.
        if let Some(previous) = previous {
            store
                .interrupt_worker(&previous.worker_generation, now_ms()?)
                .map_err(other)?;
        }
        let generation = store.new_worker_generation().map_err(other)?;
        let context = Context {
            schema_version: 1,
            directory: directory.identity(),
            repository: repository.clone(),
            database,
            worker_generation: generation.clone(),
        };
        let bytes = serde_json::to_vec(&context)?;
        let mut temporary = tempfile::NamedTempFile::new_in(directory.path())?;
        temporary.write_all(&bytes)?;
        temporary.as_file().sync_all()?;
        directory.validate()?;
        temporary
            .persist(&context_path)
            .map_err(|error| error.error)?;
        File::open(directory.path())?.sync_all()?;
        let mut verified = Vec::new();
        private_file(&context_path)?
            .take(65537)
            .read_to_end(&mut verified)?;
        if verified != bytes {
            return Err(io::Error::other("service context readback differs"));
        }
        // Recorded after the context, bound to its bytes: a crash in between
        // leaves a context without UUIDs, which keeps the exact comparison.
        if live_volumes.any_known() {
            let volumes = ContextVolumes {
                context_sha256: context_digest(&bytes),
                ..live_volumes
            };
            crate::warn_unrecorded(
                "record the service job context volumes",
                write_context_volumes(&directory, &volumes),
            );
        }
        Ok(Arc::new(Self {
            repository_key: repository.key()?,
            directory,
            database,
            repository,
            generation,
            store: Mutex::new(store),
            planner,
        }))
    }

    pub(super) fn store(&self) -> io::Result<MutexGuard<'_, JobStore>> {
        let store = self
            .store
            .lock()
            .map_err(|_| io::Error::other("job store worker panicked"))?;
        self.directory.validate()?;
        if identity(&named_private_file(&self.directory.path().join(DATABASE))?) != self.database {
            return Err(io::Error::other("service job database was replaced"));
        }
        Ok(store)
    }
}
