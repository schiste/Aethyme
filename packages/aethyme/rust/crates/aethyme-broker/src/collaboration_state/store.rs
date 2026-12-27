//! Opening the store.

use super::*;

impl CollaborationStore {
    /// Open, creating if absent, `project`'s state under `root`, after
    /// checking `root` against `forbidden`.
    pub fn open(
        root: &CollaborationRoot,
        project: &ProjectKey,
        forbidden: &[ForbiddenRoot],
    ) -> Result<Self, CollaborationStateError> {
        let root_path = check_location(root.path(), forbidden)?;
        prepare_root(&root_path)?;
        let project_dir = root_path.join(project.as_str());
        ensure_private_directory(&project_dir)?;
        let database = project_dir.join(STATE_DATABASE);
        if !database.exists() {
            // Created private before SQLite opens it, so the database and the
            // WAL and shared-memory files SQLite derives from it are never
            // readable by others, even for a moment.
            create_private_file(&database)?;
            sync_directory(&project_dir)?;
        }
        let mut connection =
            Connection::open(&database).map_err(|source| sqlite(&database, source))?;
        let durability = configure(&connection, &project_dir).map_err(|e| sqlite(&database, e))?;
        let schema_version = initialise(&mut connection, project, &database)?;
        Ok(Self {
            project: project.clone(),
            project_dir,
            connection,
            durability,
            schema_version,
        })
    }

    pub fn project(&self) -> &ProjectKey {
        &self.project
    }

    pub fn project_dir(&self) -> &Path {
        &self.project_dir
    }

    pub fn durability(&self) -> &DurabilityProfile {
        &self.durability
    }
}
