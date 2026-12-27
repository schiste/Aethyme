//! Spawning a blocked agent and its log file.

use super::*;

pub(in super::super) fn spawn_blocked_agent(
    command: &str,
    worktree: &Path,
    log: File,
    log_err: File,
    broker: Option<&Broker>,
) -> Result<GatedAgent, BrokerOpError> {
    let executable = broker.and_then(|broker| broker.agent_supervisor_executable.as_deref());
    let (mut process, nonce) = crate::agent_supervisor::process(
        command, worktree, &log, executable,
    )
    .map_err(|source| BrokerOpError::Spawn {
        command: command.to_owned(),
        source,
    })?;
    drop(log_err);
    process
        .current_dir(worktree)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(log));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        process.process_group(0);
    }
    if let Some(broker) = broker {
        broker.configure_storage_context_for_child(&mut process)?;
    }
    // Under the process-wide spawn lock: the gated agent outlives this call.
    let spawned = crate::bounded_output::spawn_serialized(&mut process);
    let child = spawned.map_err(|source| BrokerOpError::Spawn {
        command: command.to_string(),
        source,
    })?;
    let mut agent = GatedAgent {
        child,
        stdin: None,
        released: false,
    };
    agent.stdin = agent.child.stdin.take();
    if agent.stdin.is_none() {
        let error = BrokerOpError::Spawn {
            command: command.to_string(),
            source: std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "the spawned shell has no gate input",
            ),
        };
        return Err(match agent.abort() {
            Ok(()) => error,
            Err(reason) => BrokerOpError::StartAgentRollback {
                primary: Box::new(error),
                recovery: vec![format!(
                    "gated shell pid {} did not stop/reap: {reason}",
                    agent.pid()
                )],
            },
        });
    }
    let readiness = agent
        .child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("missing supervisor readiness pipe"))
        .and_then(|mut stdout| crate::agent_supervisor::await_ready(&mut stdout, &nonce));
    if let Err(source) = readiness {
        let error = BrokerOpError::Spawn {
            command: command.to_owned(),
            source,
        };
        return Err(match agent.abort() {
            Ok(()) => error,
            Err(reason) => BrokerOpError::StartAgentRollback {
                primary: Box::new(error),
                recovery: vec![reason],
            },
        });
    }
    Ok(agent)
}

pub(in super::super) fn create_agent_log(
    log_dir: &Path,
    slug: &str,
) -> Result<(CreatedAgentLog, File), BrokerOpError> {
    std::fs::create_dir_all(log_dir).map_err(|source| {
        BrokerOpError::Store(BrokerError::Io {
            path: log_dir.to_path_buf(),
            source,
        })
    })?;
    for attempt in 0..1_000_u32 {
        let name = if attempt == 0 {
            format!("{slug}.log")
        } else {
            format!("{slug}-{}.log", attempt + 1)
        };
        let path = log_dir.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => {
                let identity = AgentLogIdentity::from_file(&file).map_err(|source| {
                    let source = std::io::Error::new(
                        source.kind(),
                        format!(
                            "could not capture the newly created agent log identity; retained {}: {source}",
                            path.display()
                        ),
                    );
                    BrokerOpError::Store(BrokerError::Io {
                        path: path.clone(),
                        source,
                    })
                })?;
                return Ok((CreatedAgentLog { path, identity }, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(source) => return Err(BrokerOpError::Store(BrokerError::Io { path, source })),
        }
    }
    let path = log_dir.join(format!("{slug}-1001.log"));
    Err(BrokerOpError::Store(BrokerError::Io {
        path,
        source: std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not allocate a unique agent log name",
        ),
    }))
}

pub(in super::super) fn remove_created_agent_log(
    created_log: &CreatedAgentLog,
) -> Result<(), String> {
    match created_log
        .identity
        .matches_path_or_absent(&created_log.path)
    {
        Ok(true) => match std::fs::remove_file(&created_log.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("removal failed: {error}")),
        },
        Ok(false) => Err("the path no longer identifies the file created by this start attempt; it was preserved".into()),
        Err(error) => Err(format!("could not verify the created file identity: {error}; it was preserved")),
    }
}
