use super::*;

impl TrustedResolver for HostResolver {
    fn resolve(&self, request: &ByName) -> Result<Resolved, Refusal> {
        let _span = crate::phase_telemetry::span("mcp_hub_trusted_resolve");
        let state_dir = self
            .state_dir
            .as_deref()
            .ok_or_else(|| refuse("host_state_unavailable", "no host state directory"))?;
        let mcp_dir = state_dir.join(super::super::HOST_DIRECTORY);
        self.check_trusted_state(&mcp_dir)?;
        if request.from_worktree {
            return Err(refuse(
                "worktree_copy_refused",
                "a hub outside the sandbox never runs a session worktree's copy",
            ));
        }
        // The client's directory only names a repository: the hub works in
        // that repository's main checkout.
        let repository = match request.repo_root.as_deref() {
            Some(candidate) => {
                let main_root = main_checkout(candidate)?;
                match config::repository_anchor(&main_root) {
                    Some((root, anchor)) if root == main_root => Some((root, anchor)),
                    _ => {
                        return Err(refuse(
                            "invalid_repository",
                            format!("{} is not a Git checkout", main_root.display()),
                        ));
                    }
                }
            }
            None => None,
        };
        // The named repository's session roots, and every other place a
        // session on this host can write: host entries name no repository,
        // and their paths are checked all the same.
        let mut roots = repository
            .as_ref()
            .map(|(root, _)| session_roots(root))
            .unwrap_or_default();
        roots.extend(self.host_session_roots(&mcp_dir));
        if inside_any(
            &mcp_dir.canonicalize().unwrap_or_else(|_| mcp_dir.clone()),
            &roots,
        ) {
            return Err(refuse(
                "trust_store_unsafe",
                "the host state's mcp directory is inside a session worktree root",
            ));
        }
        let trusted_digests = repository
            .as_ref()
            .map(|(_, anchor)| trust::trusted_digests(&mcp_dir, &anchor.identity))
            .unwrap_or_default();
        let main_root = repository.as_ref().map(|(root, _)| root.clone());
        let sources = Sources {
            host_file: Some(state_dir.join(config::HOST_FILE)),
            repository,
            trusted_digests,
        };
        let checkouts = GitCheckouts;
        let loaded = {
            let _span = crate::phase_telemetry::span("mcp_hub_trusted_config_load");
            config::load(&sources, &checkouts, Some(request.name.as_str()))
        };
        let Some(entry) = loaded.find(&request.name) else {
            let errors: Vec<String> = loaded
                .errors_for(&request.name)
                .map(ToString::to_string)
                .collect();
            return Err(if errors.is_empty() {
                refuse(
                    "unknown_entry",
                    format!("no entry named {:?}", request.name),
                )
            } else {
                refuse("invalid_entry", errors.join("; "))
            });
        };
        if request.scope.is_some_and(|scope| scope != entry.scope) {
            return Err(refuse(
                "config_scope_mismatch",
                format!(
                    "{:?} is not defined in the scope the client named",
                    request.name
                ),
            ));
        }
        if !entry.trusted {
            return Err(refuse(
                "untrusted_server_entry",
                format!(
                    "{} is not trusted on this host (run `aethyme mcp trust` in the repository; \
                     any change to the file needs trust again)",
                    entry.config_path.display()
                ),
            ));
        }
        if entry.mode != super::super::config::Mode::Shared {
            return Err(refuse(
                "entry_not_shared",
                "the entry is not mode = \"shared\"",
            ));
        }
        if entry.require_client_features {
            return Err(refuse(
                "client_features_required",
                "the entry needs client features the hub never offers",
            ));
        }
        if let Some((code, message)) =
            config::required_argv_problem(&entry.argv, &entry.require_argv)
        {
            return Err(refuse(code, message));
        }
        let mcp_secret = secret::load_or_create(&mcp_dir)
            .map_err(|error| refuse("key_secret_unavailable", error.to_string()))?;
        // A repository entry works in the main checkout, a host entry in HOME:
        // never in the directory the client named.
        let cwd = match (entry.scope, &main_root) {
            (Scope::Repository, Some(root)) => root.clone(),
            _ => self
                .variable("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| mcp_dir.clone()),
        };
        let caller = Caller {
            cwd,
            path_env: self.variable("PATH").cloned(),
            npm_cache: super::super::resolve::npm_cache_dir(
                self.variable("npm_config_cache").map(OsString::as_os_str),
                self.variable("HOME").map(OsString::as_os_str),
            ),
            from_worktree: false,
            env: self.environment.clone(),
            key_secret: mcp_secret,
            key_secret_error: None,
            identity_cache: Some(mcp_dir.join(identity::CACHE_DIRECTORY)),
            limits: DEFAULT_LIMITS,
        };
        let plan = key::plan(entry, &caller, &checkouts)
            .map_err(|failure| refuse(failure.code, failure.message))?;
        if plan.copy.kind != key::CopyKind::Stable {
            return Err(refuse(
                "worktree_copy_refused",
                "the plan chose a session worktree's copy",
            ));
        }
        // Everything the server would read or run must be outside every
        // directory a session can write.
        refuse_writable_path(&plan.cwd, &roots)?;
        if let Some(path) = &plan.env_file {
            refuse_writable_path(path, &roots)?;
        }
        if let Some(path) = &plan.source {
            refuse_writable_path(path, &roots)?;
        }
        for path in config::path_like_arguments(&plan.resolution.argv, Some(&plan.cwd)) {
            refuse_writable_path(&path, &roots)?;
        }
        if !plan.resolution.resolved {
            return Err(refuse(
                plan.resolution.reason.unwrap_or("unresolved"),
                plan.resolution.message.clone().unwrap_or_default(),
            ));
        }
        if !plan.key_complete {
            return Err(refuse(
                "key_incomplete",
                "an identity of the server is missing",
            ));
        }
        super::super::connect::preflight(&plan)
            .map_err(|message| refuse("preflight_failed", message))?;
        let mut env = Vec::new();
        for (name, value) in &plan.environment.0 {
            match (name.to_str(), value.to_str()) {
                (Some(name), Some(value)) => env.push((name.to_string(), value.to_string())),
                _ => return Err(refuse("non_utf8_environment", "")),
            }
        }
        let http = match (&entry.http_path, &entry.http_auth) {
            (Some(path), Some(auth)) if plan.transport == Transport::Http => {
                Some((path.clone(), auth.clone()))
            }
            _ => None,
        };
        Ok(Resolved {
            key: plan.key.clone(),
            name: plan.name.clone(),
            argv: plan.resolution.argv.clone(),
            cwd: plan.cwd.clone(),
            env,
            http,
        })
    }
}
