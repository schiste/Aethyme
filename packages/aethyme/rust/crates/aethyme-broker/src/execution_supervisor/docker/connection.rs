//! A local or pinned connection to Docker.

use super::*;

pub(in super::super) struct Connection {
    pub cli: PathBuf,
    pub endpoint: String,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("cli", &self.cli)
            .field("endpoint", &self.endpoint)
            .finish()
    }
}

impl Connection {
    pub fn local(cli: PathBuf) -> Result<Self, SupervisorError> {
        let endpoint = if let Some(host) = std::env::var_os("DOCKER_HOST") {
            host.into_string()
                .map_err(|_| SupervisorError::Unsupported("non-UTF-8 Docker endpoint".into()))?
        } else {
            let response = call_raw(
                &cli,
                &strings(&[
                    "context",
                    "inspect",
                    "--format",
                    "{{json .Endpoints.docker.Host}}",
                ]),
                RESPONSE_LIMIT,
                CONTROL_TIMEOUT,
            )?;
            if !response.status.success() {
                return Err(SupervisorError::Infrastructure(
                    "Docker context inspection failed".into(),
                ));
            }
            serde_json::from_slice::<String>(&std::fs::read(response.file.path())?)?
        };
        if !endpoint.starts_with("unix:///") || endpoint.contains('\0') {
            return Err(SupervisorError::Unsupported(
                "Local Unix Docker endpoint required".into(),
            ));
        }
        Ok(Self { cli, endpoint })
    }

    pub fn pinned(cli: PathBuf, endpoint: &str) -> Result<Self, SupervisorError> {
        if !cli.is_absolute()
            || endpoint.len() > 4096
            || !endpoint.starts_with("unix:///")
            || endpoint.contains('\0')
            || endpoint.contains('?')
            || endpoint.contains('#')
        {
            return Err(SupervisorError::Unsupported(
                "absolute Docker CLI and explicit Unix endpoint required".into(),
            ));
        }
        let path = Path::new(endpoint.strip_prefix("unix://").expect("checked prefix"));
        let raw_path = path.as_os_str().to_string_lossy();
        let mut components = raw_path.split('/');
        let has_canonical_components = components.next() == Some("")
            && components.clone().next().is_some()
            && components.all(|part| !part.is_empty() && part != "." && part != "..");
        if !path.is_absolute()
            || raw_path.contains('%')
            || raw_path.ends_with('/')
            || !has_canonical_components
            || path.components().any(|part| {
                matches!(
                    part,
                    std::path::Component::CurDir | std::path::Component::ParentDir
                )
            })
        {
            return Err(SupervisorError::Unsupported(
                "explicit Unix Docker endpoint must be an absolute normalized path".into(),
            ));
        }
        Ok(Self {
            cli,
            endpoint: endpoint.into(),
        })
    }
}
