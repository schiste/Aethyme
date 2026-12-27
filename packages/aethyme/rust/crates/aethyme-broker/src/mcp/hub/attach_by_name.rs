use super::*;

/// Attach by name: the client names a server and the hub resolves it from
/// trusted configuration. The peer is checked first, and nothing the client
/// sent is ever run (see [`super::hub_trust`]).
pub(super) fn attach_by_name(
    hub: &Arc<Hub>,
    mut stream: UnixStream,
    reader: BufReader<UnixStream>,
    hello: &Value,
    peer: Result<(), &'static str>,
) {
    let name = hello.get("name").and_then(Value::as_str).unwrap_or("");
    // The peer first: a refused peer learns nothing about the configuration.
    if let Err(code) = peer {
        hub.refuse_attach(&mut stream, name, code);
        return;
    }
    let Some(trusted) = &hub.config.trusted else {
        hub.refuse_attach(&mut stream, name, "by_name_unsupported");
        return;
    };
    if hello.get("build").and_then(Value::as_str) != Some(build_identity().as_str()) {
        hub.refuse_attach(&mut stream, name, "build_mismatch");
        return;
    }
    let request = match ByName::from_hello(hello) {
        Ok(request) => request,
        Err(code) => {
            hub.refuse_attach(&mut stream, name, code);
            return;
        }
    };
    let resolved = match trusted.resolver.resolve(&request) {
        Ok(resolved) => resolved,
        Err(refusal) => {
            if !refusal.detail.is_empty() {
                eprintln!(
                    "aethyme mcp hub: refused {:?}: {} ({})",
                    request.name, refusal.detail, refusal.code
                );
            }
            hub.refuse_attach(&mut stream, &request.name, refusal.code);
            return;
        }
    };
    let Resolved {
        key,
        name,
        argv,
        cwd,
        env,
        http,
    } = resolved;
    let (http_path, http_auth) = match http {
        Some((path, auth)) => (Some(path), Some(auth)),
        None => (None, None),
    };
    let digest = spec_digest(&argv, &cwd, &env, http_path.as_deref(), http_auth.as_ref());
    attach_spec(
        hub,
        stream,
        reader,
        key,
        Spec {
            name,
            argv,
            cwd,
            env,
            digest,
            http_path,
            http_auth,
        },
    );
}
