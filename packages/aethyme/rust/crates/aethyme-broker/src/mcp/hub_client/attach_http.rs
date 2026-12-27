use super::*;

/// How an HTTP attach ended.
pub enum HttpAttach {
    /// The agent's session ran against the shared server and is over.
    Done(Ended),
    /// Nothing was read from stdin: run the server privately.
    Private(String),
}

/// Attach to the shared HTTP server for `plan` and bridge this process's
/// stdio to it, as one HTTP session of its own. The hub connection stays
/// open meanwhile (it keeps the server up); if the hub closes it, the
/// server is gone and this process ends.
pub fn attach_http(
    plan: &Plan,
    http_path: &str,
    auth: &HttpAuth,
    budget: Duration,
    route: Option<&ByNameRoute>,
) -> HttpAttach {
    let (stream, mut hub_reader) = match open_attach(plan, budget, Some((http_path, auth)), route) {
        Ok(opened) => opened,
        Err(reason) => return HttpAttach::Private(reason),
    };
    // The hub waits up to its own listen deadline before answering.
    let answered = stream
        .set_read_timeout(Some(INITIALIZE_BUDGET + Duration::from_secs(5)))
        .and_then(|()| read_message(&mut hub_reader));
    let control: Option<Value> = match answered {
        Ok(Some(line)) => serde_json::from_slice(&line).ok(),
        _ => None,
    };
    let Some(control) = control else {
        return HttpAttach::Private("no_ready_answer".into());
    };
    if control.get("aethyme_hub").and_then(Value::as_str) != Some("ready") {
        let reason = control
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("refused");
        return HttpAttach::Private(reason.to_string());
    }
    let Some(url) = control
        .get("url")
        .and_then(Value::as_str)
        .filter(|url| super::super::http::parse_url(url).is_some())
        .map(str::to_string)
    else {
        return HttpAttach::Private("invalid_url".into());
    };
    let token = control
        .get("token")
        .and_then(Value::as_str)
        .map(str::to_string);
    if !matches!(auth, HttpAuth::None) && token.is_none() {
        return HttpAttach::Private("token_missing".into());
    }
    if stream.set_read_timeout(None).is_err() {
        return HttpAttach::Private("hub_socket_unusable".into());
    }
    let options = BridgeOptions::new(token);
    // The hub closes this connection when the server stops or restarts:
    // the session is then gone, and the bridge ends.
    let stop = Arc::clone(&options.stop);
    let watch = thread::Builder::new()
        .name("mcp-connect-hub-watch".into())
        .spawn(move || {
            let _drained = io::copy(&mut hub_reader, &mut io::sink());
            stop.store(true, Ordering::Release);
        });
    if watch.is_err() {
        return HttpAttach::Private("hub_watch_unavailable".into());
    }
    let ended = super::super::http::bridge(
        &url,
        BufReader::new(io::stdin()),
        super::super::http::stdout_output(),
        options,
    );
    if let Ended::SessionLost(reason) = &ended {
        eprintln!(
            "aethyme mcp: {}: the shared HTTP session ended ({reason})",
            plan.name
        );
    }
    drop(stream);
    HttpAttach::Done(ended)
}
