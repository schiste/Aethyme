use super::*;

/// Attach this agent to the hub for `plan` and bridge until it leaves.
pub fn attach(plan: &Plan, budget: Duration, route: Option<&ByNameRoute>) -> Attach {
    let (mut stream, mut hub_reader) = match open_attach(plan, budget, None, route) {
        Ok(opened) => opened,
        Err(reason) => return Attach::Private(reason),
    };

    // The agent's first message is its initialize.
    let mut input = BufReader::new(io::stdin());
    let first = match read_message(&mut input) {
        Ok(Some(first)) => first,
        Ok(None) | Err(_) => return Attach::Done(0),
    };
    let mut line = first.clone();
    line.push(b'\n');
    let answered = stream
        .set_read_timeout(Some(INITIALIZE_BUDGET))
        .and_then(|()| stream.write_all(&line))
        .and_then(|()| read_message(&mut hub_reader));
    let reply = match answered {
        Ok(Some(reply)) => reply,
        _ => {
            return Attach::Replay {
                reason: "no_initialize_answer".into(),
                consumed: first,
                input,
            };
        }
    };
    if let Ok(control) = serde_json::from_slice::<Value>(&reply)
        && let Some(kind) = control.get("aethyme_hub").and_then(Value::as_str)
    {
        let reason = control
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or(kind)
            .to_string();
        return Attach::Replay {
            reason,
            consumed: first,
            input,
        };
    }
    if stream.set_read_timeout(None).is_err() {
        return Attach::Done(1);
    }
    let mut stdout = io::stdout();
    if stdout
        .write_all(&reply)
        .and_then(|()| stdout.write_all(b"\n"))
        .and_then(|()| stdout.flush())
        .is_err()
    {
        return Attach::Done(1);
    }
    // Bridge: stdin -> hub on a thread, hub -> stdout here. When the agent
    // closes stdin the hub sees the end and closes; when the hub closes, the
    // session is over.
    let Ok(mut to_hub) = stream.try_clone() else {
        return Attach::Done(1);
    };
    let pump = thread::Builder::new()
        .name("mcp-connect-stdin".into())
        .spawn(move || {
            let _copied = io::copy(&mut input, &mut to_hub);
            let _closed = to_hub.shutdown(std::net::Shutdown::Write);
        });
    if pump.is_err() {
        return Attach::Done(1);
    }
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        match hub_reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                if stdout
                    .write_all(&buffer[..read])
                    .and_then(|()| stdout.flush())
                    .is_err()
                {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    Attach::Done(0)
}

/// Run the private server as a child, replaying the consumed `initialize`
/// line, then the rest of stdin. Its stdout and stderr are this process's.
pub fn replay_private(plan: &Plan, consumed: &[u8], mut input: BufReader<Stdin>) -> u8 {
    let mut command = super::super::connect::server_command(plan);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!(
                "aethyme mcp: {}: could not start {}: {error}",
                plan.name, plan.resolution.argv[0]
            );
            return crate::exit_status::ENVIRONMENT;
        }
    };
    let Some(mut stdin) = child.stdin.take() else {
        return crate::exit_status::ENVIRONMENT;
    };
    let mut first = consumed.to_vec();
    first.push(b'\n');
    let pump = thread::Builder::new()
        .name("mcp-connect-replay".into())
        .spawn(move || {
            if stdin.write_all(&first).is_ok() {
                let _copied = io::copy(&mut input, &mut stdin);
            }
        });
    crate::warn_unrecorded("feed the private MCP server", pump);
    match child.wait() {
        Ok(status) => status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .unwrap_or(crate::exit_status::FAILED),
        Err(_) => crate::exit_status::FAILED,
    }
}
