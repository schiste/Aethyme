use super::*;

impl TrustedServerResolver for HostResolver {
    fn names(&self) -> Vec<String> {
        self.load()
            .entries
            .iter()
            .filter(|entry| entry.mode == Mode::Shared)
            .map(|entry| entry.name.clone())
            .collect()
    }

    fn resolve(&self, name: &str) -> Result<Option<ServerLaunch>, String> {
        let wanted = canonical_name(name);
        let loaded = self.load();
        let Some(entry) = loaded
            .entries
            .iter()
            .find(|entry| canonical_name(&entry.name) == wanted && entry.mode == Mode::Shared)
        else {
            let refusals: Vec<&str> = loaded
                .errors
                .iter()
                .filter(|error| {
                    error
                        .entry
                        .as_deref()
                        .is_some_and(|entry| canonical_name(entry) == wanted)
                })
                .map(|error| error.code)
                .collect();
            return if refusals.is_empty() {
                Ok(None)
            } else {
                Err(format!("invalid_entry:{}", refusals.join(",")))
            };
        };
        let caller =
            Caller::current(false).map_err(|error| format!("caller:{:?}", error.kind()))?;
        let plan =
            key::plan(entry, &caller, &GitCheckouts).map_err(|failure| failure.code.to_string())?;
        let log_directory = self.mcp_directory.join("front-door");
        match entry.transport {
            Transport::Stdio if entry.front_door_process => Ok(Some(ServerLaunch::Stdio(
                Arc::new(ProcessConnector::new(&plan, log_directory)),
            ))),
            Transport::Stdio => Ok(Some(ServerLaunch::Stdio(Arc::new(HubConnector::new(
                plan,
                log_directory,
            ))))),
            Transport::Http => {
                let path = entry
                    .http_path
                    .clone()
                    .unwrap_or_else(|| super::super::http::DEFAULT_PATH.to_string());
                let auth = entry.http_auth.clone().unwrap_or(HttpAuth::None);
                let identity = http_identity(&plan.key, &path, &auth);
                let process = ManagedProcess::new(&plan, path, auth, log_directory);
                Ok(Some(ServerLaunch::Http {
                    identity,
                    upstream: Arc::new(process),
                }))
            }
        }
    }
}

/// What makes one HTTP upstream the same as another: the plan's key plus the
/// path and authentication the front door will use, so a changed `http_auth`
/// or `http_path` never reuses a running upstream configured the old way.
pub fn http_identity(key: &str, path: &str, auth: &HttpAuth) -> String {
    let material = json!({"key": key, "http_path": path, "http_auth": auth});
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&material).unwrap_or_default())
    )
}
