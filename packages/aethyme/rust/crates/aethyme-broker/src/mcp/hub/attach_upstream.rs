use super::*;

pub(super) fn new_upstream(hub: &Arc<Hub>, key: &str, spec: Spec) -> Arc<Upstream> {
    new_upstream_in(hub, key, key, spec)
}

pub(super) fn new_upstream_in(
    hub: &Arc<Hub>,
    key: &str,
    family: &str,
    spec: Spec,
) -> Arc<Upstream> {
    Arc::new(Upstream {
        key: key.to_string(),
        family: family.to_string(),
        key_short: key[..12].to_string(),
        spec,
        state: Mutex::new(UpstreamState {
            writer: None,
            pid: None,
            router: Router::new(),
            clients: HashMap::new(),
            init: Init::NotStarted,
            protocol: None,
            negotiated: None,
            initialized_once: false,
            announce_on_ready: false,
            held: Vec::new(),
            // Not idle while its first client attaches.
            idle_since: None,
            generation: 0,
            phase: ProcessPhase::Starting,
            backoff: hub.config.initial_backoff,
            lease: None,
            record: None,
            reaped: 0,
            port: None,
            port_lease: None,
            token: None,
            last_noise_log: None,
        }),
        ready: Condvar::new(),
    })
}

pub(super) fn attach(
    hub: &Arc<Hub>,
    mut stream: UnixStream,
    reader: BufReader<UnixStream>,
    hello: &Value,
    peer: Result<(), &'static str>,
) {
    let name = hello.get("name").and_then(Value::as_str).unwrap_or("");
    // A hub outside every sandbox runs a client's argv only for a peer that
    // is not sandboxed itself (and never when it accepts no commands).
    if let Err(code) = peer {
        hub.refuse_attach(&mut stream, name, code);
        return;
    }
    if hello.get("build").and_then(Value::as_str) != Some(build_identity().as_str()) {
        hub.refuse_attach(&mut stream, name, "build_mismatch");
        return;
    }
    if !hub.config.accept_client_commands {
        hub.refuse_attach(&mut stream, name, "client_commands_refused");
        return;
    }
    let Some((key, spec)) = spec_from_hello(hello) else {
        hub.refuse_attach(&mut stream, name, "invalid_attach");
        return;
    };
    attach_spec(hub, stream, reader, key, spec);
}
