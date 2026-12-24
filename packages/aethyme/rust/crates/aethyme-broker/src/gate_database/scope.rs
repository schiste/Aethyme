//! Resolving the broker database scope of a gate.

use super::*;

pub(super) fn parse(value: &OsStr) -> Option<Scope> {
    let scope: Scope = serde_json::from_str(value.to_str()?).ok()?;
    (scope.fallback.is_absolute()
        && scope.repositories.values().any(|db| db == &scope.fallback)
        && scope
            .repositories
            .iter()
            .all(|(root, db)| root.is_absolute() && db.is_absolute()))
    .then_some(scope)
}

/// Preserve ancestor gate bindings so an inner gate cannot expose an outer
/// gate's primary checkout. Failure to identify the repository refuses launch.
pub(crate) fn for_child(
    cwd: &Path,
    database: &Path,
    inherited: Option<&OsStr>,
) -> std::io::Result<String> {
    let root = crate::GitRepo::discover(cwd)
        .and_then(|repo| repo.main_root())
        .map_err(std::io::Error::other)?
        .canonicalize()?;
    let mut scope = match inherited {
        Some(value) => parse(value).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid inherited gate database scope; refusing to drop ancestor isolation",
            )
        })?,
        None => Scope::default(),
    };
    // The tempfile parent exists already; the database need not exist yet.
    let database = database
        .parent()
        .ok_or_else(|| std::io::Error::other("gate database has no parent"))?
        .canonicalize()?
        .join(
            database
                .file_name()
                .ok_or_else(|| std::io::Error::other("gate database has no filename"))?,
        );
    scope.repositories.insert(root, database.clone());
    scope.fallback = database;
    serde_json::to_string(&scope).map_err(std::io::Error::other)
}

/// Where a child process's broker database lives.
///
/// Outside a gate (no scope) this is the historical rule: the override
/// verbatim, else `<repo>/.aethyme/broker.db`. Inside a gate the scope names
/// the repositories whose real storage the gate must never touch (#361), and
/// resolution fails closed around them:
///
/// - a protected repository always resolves to its disposable database, even
///   when a child removed or blanked the override -- dropping an environment
///   variable must not be how a gate binary reaches the operator's state;
/// - an explicit override naming a protected repository's real database is
///   refused rather than honoured;
/// - an unreadable scope is refused rather than ignored, because ignoring it
///   is exactly the fallback to the live database the scope exists to stop.
///
/// Independent fixture repositories keep their own `<repo>/.aethyme/broker.db`,
/// and an explicit override that names some other file still wins, so a test
/// harness nested in a gate can pin a database it owns.
pub(crate) fn resolve(
    repo_root: &Path,
    override_value: Option<&OsStr>,
    scope_value: Option<&OsStr>,
) -> Result<PathBuf, String> {
    let pinned = override_value
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let Some(scope_value) = scope_value else {
        return Ok(pinned.unwrap_or_else(|| repo_root.join(crate::BROKER_DB_RELPATH)));
    };
    let scope = parse(scope_value).ok_or_else(|| {
        format!(
            "{SCOPE_ENV} is set but unreadable; refusing to resolve broker state \
             that could be the host's shared database"
        )
    })?;
    if let Some(pinned) = pinned.as_ref().filter(|pinned| **pinned != scope.fallback) {
        if let Some(root) = scope.protected_root_of(pinned) {
            return Err(format!(
                "{} names the shared broker database of {}, which this gate protects",
                crate::BROKER_DB_ENV,
                root.display()
            ));
        }
        return Ok(pinned.clone());
    }
    let Ok(root) = repo_root.canonicalize() else {
        // Uncertain identity must not fall back to a potentially live DB.
        return Ok(scope.fallback);
    };
    Ok(scope
        .repositories
        .get(&root)
        .cloned()
        .unwrap_or_else(|| repo_root.join(crate::BROKER_DB_RELPATH)))
}

impl Scope {
    /// The protected repository whose real database `path` names, if any.
    fn protected_root_of(&self, path: &Path) -> Option<&Path> {
        let canonical = path
            .parent()
            .and_then(|parent| parent.canonicalize().ok())
            .zip(path.file_name())
            .map(|(parent, name)| parent.join(name));
        self.repositories.keys().map(PathBuf::as_path).find(|root| {
            let live = root.join(crate::BROKER_DB_RELPATH);
            path == live || canonical.as_deref() == Some(live.as_path())
        })
    }
}
