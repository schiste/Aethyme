//! Handing follow-up work to an agent session.

use super::*;

pub(super) fn dispatch_to_agent(
    broker: &mut Broker,
    options: &PrCheckOptions,
    pr: &PrSummary,
    prompt_path: Option<&PathBuf>,
) -> Result<PrDispatchReport, BrokerOpError> {
    let prompt_path = prompt_path.expect("dispatch requires a prompt path");
    if !options.dispatch {
        return Ok(PrDispatchReport {
            status: PrDispatchStatus::NotRequested,
            session_id: None,
            prompt_path: Some(path_string(prompt_path)),
            command: None,
            message: "dispatch not requested; prompt is ready on disk".into(),
        });
    }

    if let Some(agent) = find_existing_agent(broker, &options.agent_name, options.now_ms)? {
        return Ok(PrDispatchReport {
            status: PrDispatchStatus::ExistingSessionPromptReady,
            session_id: Some(agent.session.id),
            prompt_path: Some(path_string(prompt_path)),
            command: None,
            message: format!(
                "existing {} session {} matched; prompt is ready on disk",
                options.agent_name, agent.session.id
            ),
        });
    }

    let task = format!("{} PR #{} follow-up", options.agent_name, pr.number);
    let command = options.agent_command.clone().unwrap_or_else(|| {
        format!(
            "codex exec --dangerously-bypass-approvals-and-sandbox \"$(cat {})\"",
            shell_word(&prompt_path.to_string_lossy())
        )
    });
    // `agent_name` is a dispatch label ("Push2prod"), not a Git identity —
    // no address to go with it, so there is nothing honest to record here.
    // The dispatched agent names itself with `adopt --reuse --agent`.
    let session = broker.start_agent(&task, &command, None)?;
    Ok(PrDispatchReport {
        status: PrDispatchStatus::SpawnedSession,
        session_id: Some(session.id),
        prompt_path: Some(path_string(prompt_path)),
        command: Some(command),
        message: format!("spawned {} session {}", options.agent_name, session.id),
    })
}

fn find_existing_agent(
    broker: &mut Broker,
    agent_name: &str,
    now_ms: i64,
) -> Result<Option<AgentView>, BrokerOpError> {
    let agent_name = agent_name.to_lowercase();
    let mut agents = broker.agents(now_ms)?;
    agents.sort_by_key(|agent| match agent.derived_status {
        SessionStatus::Active => 0,
        SessionStatus::Idle => 1,
        SessionStatus::Stale => 2,
        SessionStatus::Exited => 3,
        SessionStatus::Closed | SessionStatus::Cleaned => 4,
    });
    Ok(agents.into_iter().find(|agent| {
        matches!(
            agent.derived_status,
            SessionStatus::Active | SessionStatus::Idle
        ) && session_matches_agent(agent, &agent_name)
    }))
}

fn session_matches_agent(agent: &AgentView, needle: &str) -> bool {
    let haystacks = [
        agent.session.task.as_deref(),
        agent.session.command.as_deref(),
        Some(agent.session.branch.as_str()),
    ];
    haystacks.into_iter().flatten().any(|value| {
        let value = value.to_lowercase();
        value.contains(needle)
    })
}

pub(super) fn write_prompt(
    main_root: &Path,
    pr_number: i64,
    now_ms: i64,
    prompt: &str,
) -> Result<PathBuf, BrokerError> {
    let dir = main_root.join(".aethyme/run/pr-follow-up");
    std::fs::create_dir_all(&dir).map_err(|source| BrokerError::Io {
        path: dir.clone(),
        source,
    })?;
    let path = dir.join(format!("pr-{pr_number}-{now_ms}.md"));
    std::fs::write(&path, prompt).map_err(|source| BrokerError::Io {
        path: path.clone(),
        source,
    })?;
    Ok(path)
}
