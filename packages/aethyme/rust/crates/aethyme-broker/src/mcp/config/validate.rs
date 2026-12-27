use super::*;

pub(super) fn validate_entry(
    raw: RawEntry,
    path: &Path,
    scope: Scope,
    anchor: Option<&RepositoryAnchor>,
    checkouts: &dyn Checkouts,
) -> Result<Entry, Box<ConfigError>> {
    let name = raw.name.clone();
    let refuse = |field: &'static str, code: &'static str, message: String| {
        Box::new(ConfigError {
            file: path.to_path_buf(),
            entry: Some(name.clone()),
            field: Some(field),
            code,
            message,
        })
    };
    let name_ok = !raw.name.is_empty()
        && raw.name.len() <= 64
        && raw
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !name_ok {
        return Err(refuse(
            "name",
            "invalid_name",
            "use 1-64 characters from A-Z, a-z, 0-9, '-', '_' and '.'".into(),
        ));
    }
    if raw.argv.is_empty() || raw.argv[0].is_empty() {
        return Err(refuse(
            "argv",
            "empty_argv",
            "argv needs at least the program".into(),
        ));
    }
    // The declared argv here; `connect` checks again once caller arguments
    // and `base_args` are applied (see [`required_argv_problem`]).
    if let Some((code, message)) = required_argv_problem(&raw.argv, &raw.require_argv) {
        return Err(refuse("argv", code, message));
    }
    let front_door_process = match raw.front_door_upstream.as_deref() {
        None => false,
        Some("process") if raw.transport == Transport::Stdio => true,
        Some(_) => {
            return Err(refuse(
                "front_door_upstream",
                "invalid_front_door_upstream",
                "front_door_upstream is \"process\" and applies only to transport = \"stdio\""
                    .into(),
            ));
        }
    };
    let http_auth = match (raw.transport, raw.http_auth.as_deref()) {
        (Transport::Stdio, None) if !raw.http_unauthenticated => None,
        (Transport::Stdio, _) => {
            return Err(refuse(
                "http_auth",
                "http_field_without_http",
                "http_auth and http_unauthenticated apply only to transport = \"http\"".into(),
            ));
        }
        (Transport::Http, None) => {
            return Err(refuse(
                "http_auth",
                "missing_http_auth",
                "an HTTP entry must state http_auth: \"bearer_env:<NAME>\" (preferred), \
                 \"bearer_file:<flag>\" or \"none\""
                    .into(),
            ));
        }
        (Transport::Http, Some(text)) => match HttpAuth::parse(text) {
            None => {
                return Err(refuse(
                    "http_auth",
                    "invalid_http_auth",
                    format!(
                        "{text:?} is not \"bearer_env:<NAME>\", \"bearer_file:<flag>\" or \
                         \"none\""
                    ),
                ));
            }
            Some(HttpAuth::None) if !raw.http_unauthenticated => {
                return Err(refuse(
                    "http_auth",
                    "unauthenticated_http",
                    "with http_auth = \"none\" any local process can connect to the server's \
                     loopback port and drive it; set http_unauthenticated = true to accept \
                     that, or use a bearer token"
                        .into(),
                ));
            }
            Some(auth) => Some(auth),
        },
    };
    let http_path = match (raw.transport, raw.http_path.as_deref()) {
        (Transport::Stdio, Some(_)) => {
            return Err(refuse(
                "http_path",
                "http_path_without_http",
                "http_path applies only to transport = \"http\"".into(),
            ));
        }
        (Transport::Stdio, None) => None,
        (Transport::Http, path) => {
            let path = path.unwrap_or(super::super::http::DEFAULT_PATH);
            let path_ok = path.starts_with('/')
                && path.len() <= 256
                && path.chars().all(|c| c.is_ascii_graphic());
            if !path_ok {
                return Err(refuse(
                    "http_path",
                    "invalid_http_path",
                    "use an absolute URL path of printable characters without spaces, e.g. \
                     \"/mcp\""
                        .into(),
                ));
            }
            Some(path.to_string())
        }
    };
    let base = match (scope, anchor) {
        (Scope::Repository, Some(anchor)) => Some(anchor.main_root.as_path()),
        _ => None,
    };
    let anchored = |field: &'static str, value: &str, relative_to: Option<&Path>| {
        let candidate = PathBuf::from(value);
        if candidate.is_absolute() {
            return Ok(canonical_or_lexical(&candidate));
        }
        match relative_to {
            Some(base) => Ok(canonical_or_lexical(&base.join(candidate))),
            None => Err(refuse(
                field,
                "relative_path",
                format!(
                    "{value:?} is relative; host entries need absolute paths (`~` is not expanded)"
                ),
            )),
        }
    };
    let cwd = raw
        .cwd
        .as_deref()
        .map(|value| anchored("cwd", value, base))
        .transpose()?;
    let env_file = raw
        .env_file
        .as_deref()
        .map(|value| anchored("env_file", value, cwd.as_deref().or(base)))
        .transpose()?;
    let source = raw
        .source
        .as_deref()
        .map(|value| anchored("source", value, cwd.as_deref().or(base)))
        .transpose()?;
    for variable in &raw.env_allow {
        if !super::super::envfile::valid_name(variable) {
            return Err(refuse(
                "env_allow",
                "invalid_env_name",
                format!("{variable:?} is not an environment variable name"),
            ));
        }
    }
    let flavour = raw.flavour.clone().unwrap_or_default();
    if flavour.len() > 64 || flavour.chars().any(char::is_control) {
        return Err(refuse(
            "flavour",
            "invalid_flavour",
            "use at most 64 printable characters".into(),
        ));
    }
    let managed = super::super::managed::validate_spec(
        &super::super::managed::RawSpec {
            managed: raw.managed,
            match_packages: &raw.match_packages,
            match_executables: &raw.match_executables,
            repair: raw.repair,
            args: raw.args,
            base_args: &raw.base_args,
            argv: &raw.argv,
        },
        scope,
    )
    .map_err(|(field, code, message)| refuse(field, code, message))?;
    if let Some(path) = &source
        && !path.exists()
    {
        return Err(refuse(
            "source",
            "missing_source",
            format!("{} does not exist", path.display()),
        ));
    }

    let mut paths: Vec<(&'static str, PathBuf)> = Vec::new();
    paths.extend(cwd.clone().map(|path| ("cwd", path)));
    paths.extend(source.clone().map(|path| ("source", path)));
    paths.extend(env_file.clone().map(|path| ("env_file", path)));
    paths.extend(
        path_like_arguments(&raw.argv, cwd.as_deref().or(base))
            .into_iter()
            .map(|path| ("argv", path)),
    );

    // Repository entries stay inside their repository, symlinks resolved.
    if let Some(root) = base {
        for (field, path) in &paths {
            if !path.starts_with(root) {
                return Err(refuse(
                    field,
                    "outside_repository",
                    format!(
                        "{} is outside the repository {}; a repository entry may only name \
                         paths inside its repository (declare the server in the host file \
                         instead)",
                        path.display(),
                        root.display()
                    ),
                ));
            }
        }
    }

    // Stable copies only: a session worktree disappears with its session.
    for (field, path) in paths {
        if let Some(worktree) = checkouts.session_worktree(&path) {
            return Err(refuse(
                field,
                "session_worktree_path",
                format!(
                    "{} is inside the broker session worktree {}; sessions are cleaned up when \
                     they finish, so the entry would break. Point it at a stable copy (the main \
                     checkout or another directory no session owns); `aethyme mcp connect` run \
                     from a session worktree picks that worktree's copy by itself",
                    path.display(),
                    worktree.root.display()
                ),
            ));
        }
    }

    Ok(Entry {
        name: raw.name,
        scope,
        mode: raw.mode,
        transport: raw.transport,
        argv: raw.argv,
        cwd,
        env_file,
        env_inherit: raw.env_inherit,
        env_allow: raw.env_allow,
        source,
        flavour,
        allow_cached: raw.allow_cached,
        require_client_features: raw.require_client_features,
        require_argv: raw.require_argv,
        http_path,
        http_auth,
        front_door_process,
        repository: match scope {
            Scope::Repository => anchor.cloned(),
            Scope::Host => None,
        },
        config_path: path.to_path_buf(),
        trusted: scope == Scope::Host,
        managed,
    })
}
