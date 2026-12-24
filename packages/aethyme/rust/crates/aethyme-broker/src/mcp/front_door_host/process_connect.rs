use super::*;

impl StdioConnector for ProcessConnector {
    fn kind(&self) -> &'static str {
        "stdio_process"
    }

    fn connect(&self, initialize: &[u8]) -> Result<(StdioChannel, Vec<u8>), String> {
        let _span = crate::phase_telemetry::span("mcp_front_door_upstream_start");
        if self.argv.is_empty() {
            return Err("empty_argv".into());
        }
        let slot = match &self.cap {
            Some((live, max)) => {
                if live.fetch_add(1, Ordering::AcqRel) >= *max {
                    live.fetch_sub(1, Ordering::AcqRel);
                    return Err("private_cap".into());
                }
                Some(PrivateSlot(Arc::clone(live)))
            }
            None => None,
        };
        let log = open_capped_log(&self.log)
            .map_err(|error| format!("upstream_log:{:?}", error.kind()))?;
        let mut child = Command::new(&self.argv[0])
            .args(&self.argv[1..])
            .current_dir(&self.cwd)
            .env_clear()
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log)
            .process_group(0)
            .spawn()
            .map_err(|error| format!("upstream_spawn_failed:{:?}", error.kind()))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            drop(child.kill());
            drop(child.wait());
            return Err("upstream_pipes_unavailable".into());
        };
        // From here the guard stops the process on any early return.
        let mut process = SessionProcess {
            child: Some(child),
            stdin: Some(stdin),
            _slot: slot,
        };
        let mut line = initialize.to_vec();
        line.push(b'\n');
        process
            .write_all(&line)
            .and_then(|()| process.flush())
            .map_err(|error| format!("upstream_write:{:?}", error.kind()))?;
        // The first line is read on a helper thread so a server that never
        // answers is stopped after the budget instead of hanging the request.
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("mcp-front-door-init".into())
            .spawn(move || {
                let mut reader: Box<dyn BufRead + Send> = Box::new(BufReader::new(stdout));
                let first = read_json_message(&mut reader);
                drop(sender.send((reader, first)));
            })
            .map_err(|_| "no_thread".to_string())?;
        let (reader, first) = receiver
            .recv_timeout(PROCESS_INITIALIZE_BUDGET)
            .map_err(|_| "initialize_timeout".to_string())?;
        let reply = match first {
            Ok(Some(reply)) => reply,
            _ => return Err("no_initialize_answer".into()),
        };
        Ok((
            StdioChannel {
                writer: Box::new(process),
                reader,
            },
            reply,
        ))
    }
}
