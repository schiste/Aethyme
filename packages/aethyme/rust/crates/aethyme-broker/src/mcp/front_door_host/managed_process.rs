use super::*;

// ---------------------------------------------------------------------------
// HTTP: a process the front door runs

pub(super) struct Running {
    pub(super) child: Child,
    pub(super) port: u16,
    pub(super) token: Option<String>,
    /// Holds the 0700 directory a `bearer_file` token lives in.
    pub(super) _token_directory: tempfile::TempDir,
}

#[derive(Default)]
pub(super) struct ProcessState {
    pub(super) running: Option<Running>,
    pub(super) failed: Option<(Instant, String)>,
}

/// An HTTP server the front door starts and stops.
pub struct ManagedProcess {
    pub(super) argv: Vec<String>,
    pub(super) cwd: PathBuf,
    pub(super) env: Vec<(OsString, OsString)>,
    pub(super) path: String,
    pub(super) auth: HttpAuth,
    pub(super) log: PathBuf,
    pub(super) state: Mutex<ProcessState>,
}

impl ManagedProcess {
    pub fn new(plan: &Plan, path: String, auth: HttpAuth, log_directory: PathBuf) -> Self {
        Self {
            argv: plan.resolution.argv.clone(),
            cwd: plan.cwd.clone(),
            env: plan.environment.0.clone(),
            path,
            auth,
            log: log_directory.join(format!("upstream-{}.log", plan.key_short)),
            state: Mutex::new(ProcessState::default()),
        }
    }

    pub(super) fn open_log(&self) -> io::Result<std::fs::File> {
        use std::os::unix::fs::DirBuilderExt;
        if let Some(directory) = self.log.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(directory)?;
        }
        if std::fs::metadata(&self.log).is_ok_and(|metadata| metadata.len() > LOG_LIMIT) {
            std::fs::remove_file(&self.log)?;
        }
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&self.log)
    }

    pub(super) fn start(&self) -> Result<Running, String> {
        let _span = crate::phase_telemetry::span("mcp_front_door_upstream_start");
        if self.argv.is_empty() {
            return Err("empty_argv".into());
        }
        let port = super::super::http::free_port()
            .map_err(|error| format!("no_free_port:{:?}", error.kind()))?;
        let token = match self.auth {
            HttpAuth::None => None,
            HttpAuth::BearerEnv { .. } | HttpAuth::BearerFile { .. } => Some(
                super::super::http::new_token()
                    .map_err(|error| format!("token_unavailable:{:?}", error.kind()))?,
            ),
        };
        let token_directory = tempfile::Builder::new()
            .prefix("aethyme-mcp-token-")
            .tempdir()
            .map_err(|error| format!("token_directory:{:?}", error.kind()))?;
        let (extra_argv, token_env) =
            super::super::http::deliver_token(&self.auth, token.as_deref(), token_directory.path())
                .map_err(|error| format!("token_file:{:?}", error.kind()))?;
        let mut argv = super::super::http::with_port(&self.argv, port);
        argv.extend(extra_argv);
        let log = self
            .open_log()
            .map_err(|error| format!("upstream_log:{:?}", error.kind()))?;
        let errors = log
            .try_clone()
            .map_err(|error| format!("upstream_log:{:?}", error.kind()))?;
        let mut command = Command::new(&argv[0]);
        command
            .args(&argv[1..])
            .current_dir(&self.cwd)
            .env_clear()
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .env(super::super::http::PORT_ENV, port.to_string())
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(errors)
            .process_group(0);
        if let Some((name, value)) = token_env {
            command.env(name, value);
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("upstream_spawn_failed:{:?}", error.kind()))?;
        let mut ready = super::super::http::wait_owned(
            port,
            child.id(),
            &mut child,
            super::super::http::LISTEN_TIMEOUT,
        );
        if ready.is_ok() && token.is_some() {
            ready = match super::super::http::probe_token(port, &self.path).refusal() {
                None => Ok(()),
                Some(reason) => Err(reason),
            };
        }
        if let Err(reason) = ready {
            super::super::http::stop_child(&mut child);
            return Err(reason);
        }
        Ok(Running {
            child,
            port,
            token,
            _token_directory: token_directory,
        })
    }
}
