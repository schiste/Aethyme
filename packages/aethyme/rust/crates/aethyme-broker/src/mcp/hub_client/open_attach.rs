use super::*;

/// Send `hello` on `stream` and read the hub's answer: the stream (and its
/// reader) once the hub accepted, or why not.
pub(super) fn send_hello(
    mut stream: UnixStream,
    hello: &Value,
    deadline: Instant,
) -> Result<(UnixStream, BufReader<UnixStream>), String> {
    let mut hub_reader = stream
        .try_clone()
        .map(BufReader::new)
        .map_err(|_| "hub_socket_unusable")?;
    let accepted = stream
        .set_read_timeout(Some(remaining(deadline)))
        .and_then(|()| stream.write_all(&jsonrpc::encode(hello)))
        .and_then(|()| read_message(&mut hub_reader));
    let reply: Option<Value> = match accepted {
        Ok(Some(line)) => serde_json::from_slice(&line).ok(),
        _ => None,
    };
    match reply {
        Some(reply) if reply.get("ok") == Some(&Value::Bool(true)) => Ok((stream, hub_reader)),
        Some(reply) => Err(reply
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("refused")
            .to_string()),
        None => Err("hub_no_answer".into()),
    }
}

/// How an attach by name ended without a session.
pub(super) enum ByNameFailure {
    /// The socket is held by a hub that takes commands (or there is no
    /// launchd hub to start): attach the old way.
    Unsupported,
    /// Refused or unreachable: run the server privately.
    Refused(String),
}

/// Attach by name to the launchd hub, starting it through launchd when
/// nobody answers. Only a hub run by this user is spoken to, and it is sent
/// no command.
pub(super) fn open_by_name(
    paths: &HubPaths,
    route: &ByNameRoute,
    deadline: Instant,
) -> Result<(UnixStream, BufReader<UnixStream>), ByNameFailure> {
    let _span = crate::phase_telemetry::span("mcp_connect_attach_by_name");
    let stream = match UnixStream::connect(&paths.socket) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            if !super::super::hub_service::start(&paths.directory) {
                return Err(ByNameFailure::Unsupported);
            }
            wait_for_socket(paths, deadline).map_err(ByNameFailure::Refused)?
        }
        Err(error) => {
            return Err(ByNameFailure::Refused(format!(
                "hub_unreachable:{:?}",
                error.kind()
            )));
        }
    };
    if super::super::hub::peer_uid(&stream).ok() != Some(transport::owner()) {
        return Err(ByNameFailure::Refused("hub_peer_mismatch".into()));
    }
    send_hello(stream, &route.hello(), deadline).map_err(|reason| {
        if reason == "by_name_unsupported" {
            ByNameFailure::Unsupported
        } else {
            ByNameFailure::Refused(reason)
        }
    })
}

/// Find or start the hub and send the attach hello (`http_path` for an
/// HTTP server); the stream once the hub accepted, or why not. With a
/// `route` and an installed, current launchd agent the hub is asked by name
/// first (it resolves trusted configuration itself); a hub that takes
/// commands instead is attached to as before.
pub(crate) fn open_attach(
    plan: &Plan,
    budget: Duration,
    http: Option<(&str, &HttpAuth)>,
    route: Option<&ByNameRoute>,
) -> Result<(UnixStream, BufReader<UnixStream>), String> {
    let deadline = Instant::now() + budget;
    let directory = hub_directory().ok_or("hub_directory_unusable")?;
    let paths = HubPaths::new(&directory);
    if SocketAddr::from_pathname(&paths.socket).is_err() {
        return Err("socket_path_too_long".into());
    }
    // Marks any hub (of any build) recorded, even if that hub has exited.
    if let Some(reason) = super::super::hub::unhealthy_reason(&directory, &plan.key) {
        return Err(format!("unhealthy:{reason}"));
    }
    if let Some(route) = route
        && super::super::hub_service::service_ready(&directory)
    {
        match open_by_name(&paths, route, deadline) {
            Ok(opened) => return Ok(opened),
            Err(ByNameFailure::Refused(reason)) => return Err(reason),
            Err(ByNameFailure::Unsupported) => {}
        }
    }
    let mut environment = Vec::new();
    for (name, value) in &plan.environment.0 {
        match (name.to_str(), value.to_str()) {
            (Some(name), Some(value)) => environment.push(json!([name, value])),
            _ => return Err("non_utf8_environment".into()),
        }
    }
    let stream = connect_or_start(&paths, deadline)?;
    // Argv and environment go only to a hub run by this user.
    if super::super::hub::peer_uid(&stream).ok() != Some(transport::owner()) {
        return Err("hub_peer_mismatch".into());
    }
    let mut hello = json!({
        "hub": 1,
        "op": "attach",
        "build": build_identity(),
        "key": plan.key,
        "name": plan.name,
        "argv": plan.resolution.argv,
        "cwd": plan.cwd,
        "env": environment,
    });
    if let Some((path, auth)) = http {
        hello["transport"] = json!("http");
        hello["path"] = json!(path);
        hello["auth"] = json!(auth);
    }
    send_hello(stream, &hello, deadline)
}
