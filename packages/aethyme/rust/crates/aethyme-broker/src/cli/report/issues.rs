//! Issue upserts, issue sets and sub-issues.

use super::*;

/// Apply a validated issue-set manifest through the coordinated GitHub lane.
fn run_issue_set_apply(parsed: Parsed) -> Result<(), UsageError> {
    let usage = "issues apply <manifest.toml> --repo <owner/name> --session <id> --reason <authorization> [--dry-run]";
    if parsed.positional.len() != 2 {
        return Err(UsageError::Message(format!("expected {usage}")));
    }
    let repository = parsed
        .repository
        .as_deref()
        .ok_or_else(|| UsageError::Message(format!("expected {usage}")))?;
    let session_id = parsed
        .session
        .ok_or_else(|| UsageError::Message(format!("expected {usage}")))?;
    let reason = parsed
        .reason
        .as_deref()
        .filter(|reason| !reason.trim().is_empty())
        .ok_or_else(|| UsageError::Message(format!("expected {usage}")))?;
    let cwd = std::env::current_dir().map_err(|error| UsageError::Message(error.to_string()))?;
    let repo = crate::GitRepo::discover(&cwd)?;
    repo.resolve_remote_target("origin", Some(repository))
        .map_err(|error| UsageError::Message(error.to_string()))?;
    let manifest =
        crate::issue_set::ValidatedManifest::load(std::path::Path::new(&parsed.positional[1]))
            .map_err(UsageError::Message)?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let run_dir = crate::host_state::default_host_state_dir()
        .ok_or_else(|| {
            UsageError::Message("cannot resolve host state for issue-set coordination".into())
        })?
        .join("issue-sets");
    let mut github = crate::issue_set_github::GithubIssueSet {
        broker: &mut broker,
        session_id,
        repository: repository.to_owned(),
        reason: reason.to_owned(),
    };
    if parsed.dry_run {
        let entries: std::collections::BTreeMap<_, _> = std::iter::once(&manifest.manifest.parent)
            .chain(&manifest.manifest.issues)
            .map(|entry| (entry.key.clone(), entry))
            .collect();
        let existing = crate::issue_set_apply::plan(&manifest, &run_dir, repository, &mut github)
            .map_err(UsageError::Message)?;
        let mut plan = Vec::new();
        for key in &manifest.order {
            if existing[key].is_none() {
                plan.push(serde_json::json!({"action": "create", "key": key, "number": null}));
            }
        }
        for entry in &manifest.manifest.issues {
            plan.push(serde_json::json!({"action": "ensure_sub_issue", "parent": manifest.manifest.parent.key, "child": entry.key}));
        }
        for entry in entries.values() {
            for dependency in &entry.depends_on {
                plan.push(serde_json::json!({"action": "ensure_dependency", "issue": entry.key, "blocked_by": dependency}));
            }
        }
        for key in &manifest.order {
            plan.push(serde_json::json!({"action": "update", "key": key, "number": existing[key]}));
        }
        if parsed.json {
            out!("{}", serde_json::to_string_pretty(&plan)?);
        } else {
            for item in &plan {
                out!("{}", item);
            }
        }
        return Ok(());
    }
    github
        .require_issue_sets_policy()
        .map_err(UsageError::Message)?;
    let result = crate::issue_set_apply::apply(&manifest, &run_dir, repository, &mut github)
        .map_err(UsageError::Message)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        for (key, number) in result {
            out!("{key}: #{number}");
        }
    }
    Ok(())
}

pub(super) fn sub_issue_database_id(value: &serde_json::Value, number: u64) -> Option<u64> {
    if value.get("pull_request").is_some() || value.get("number")?.as_u64()? != number {
        return None;
    }
    value.get("id")?.as_u64().filter(|id| *id > 0)
}

/// Resolve issue numbers before sending narrowly scoped, journaled mutations.
pub(super) fn run_sub_issue(parsed: Parsed) -> Result<(), UsageError> {
    let usage = "issues sub-issue add|remove <parent> <child>... --repo <owner/name> --session <id> --reason <authorization>";
    let action = parsed.positional.get(1).map(String::as_str);
    let (method, resource) = match action {
        Some("add") => ("POST", "sub_issues"),
        Some("remove") => ("DELETE", "sub_issue"),
        _ => return Err(UsageError::Message(format!("expected {usage}"))),
    };
    if parsed.positional.len() < 4 {
        return Err(UsageError::Message(format!("expected {usage}")));
    }
    let repository = parsed
        .repository
        .as_deref()
        .ok_or_else(|| UsageError::Message(format!("expected {usage}")))?;
    let valid_part = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    let parts: Vec<_> = repository.split('/').collect();
    if parts.len() != 2 || !parts.iter().all(|part| valid_part(part)) {
        return Err(UsageError::Message(
            "--repo must be an owner/name pair".into(),
        ));
    }
    let session_id = parsed
        .session
        .ok_or_else(|| UsageError::Message(format!("expected {usage}")))?;
    let reason = parsed
        .reason
        .as_ref()
        .filter(|reason| !reason.trim().is_empty())
        .ok_or_else(|| UsageError::Message(format!("expected {usage}")))?;
    let numbers: Vec<u64> = parsed.positional[2..]
        .iter()
        .map(|value| {
            value
                .parse::<u64>()
                .ok()
                .filter(|number| *number > 0)
                .ok_or_else(|| UsageError::Message(format!("invalid issue number {value:?}")))
        })
        .collect::<Result<_, _>>()?;
    let parent = numbers[0];
    let mut seen = std::collections::BTreeSet::new();
    if numbers[1..]
        .iter()
        .any(|child| *child == parent || !seen.insert(*child))
    {
        return Err(UsageError::Message(
            "children must be distinct and different from the parent".into(),
        ));
    }
    // Resolve every child before any write so an invalid later number cannot
    // leave a partially applied request. GitHub expects a database ID, not
    // the user-facing issue number.
    let mut children = Vec::new();
    for child in &numbers[1..] {
        let endpoint = format!("repos/{repository}/issues/{child}");
        let output = crate::operations::github_command()
            .args(["api", &endpoint])
            .output()
            .map_err(|error| UsageError::Message(format!("cannot run gh: {error}")))?;
        if !output.status.success() {
            return Err(UsageError::Message(format!(
                "cannot resolve issue #{child}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|error| {
            UsageError::Message(format!("invalid issue response for #{child}: {error}"))
        })?;
        let id = sub_issue_database_id(&value, *child).ok_or_else(|| {
            UsageError::Message(format!("#{child} is not an issue with a valid database ID"))
        })?;
        children.push((*child, id));
    }
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let mut results = Vec::new();
    for (child, id) in children {
        let report = broker
            .run_coordinated_operation(crate::CoordinatedCommand {
                session_id,
                provider: crate::OperationProvider::Github,
                repository: Some(repository.to_owned()),
                resolved_target: None,
                scope: Some("issues/sub-issues".into()),
                declared_effect: Some(crate::OperationEffect::Write),
                destructive_confirmed: false,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some(reason.clone()),
                args: vec![
                    "api".into(),
                    "-X".into(),
                    method.into(),
                    format!("repos/{repository}/issues/{parent}/{resource}"),
                    "-F".into(),
                    format!("sub_issue_id={id}"),
                ],
            })
            .map_err(|error| {
                UsageError::Message(format!(
                    "sub-issue #{child} failed after {} completed: {error}",
                    results.len()
                ))
            })?;
        if let Some(recovery) = report.unknown_outcome_recovery() {
            return Err(UsageError::Message(format!(
                "sub-issue #{child} has an unknown outcome after {} completed: {recovery}",
                results.len()
            )));
        }
        if !report.command_success {
            return Err(UsageError::Message(format!(
                "sub-issue #{child} failed after {} completed (operation {}): {}",
                results.len(),
                report.operation.id,
                report.stderr.trim()
            )));
        }
        results.push(
            serde_json::json!({"parent": parent, "child": child, "operation": report.operation.id}),
        );
    }
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&results)?);
    } else {
        for result in results {
            out!(
                "Sub-issue #{} {} parent #{} (operation {})",
                result["child"],
                action.unwrap_or_default(),
                parent,
                result["operation"]
            );
        }
    }
    Ok(())
}

/// `broker issues upsert`: one issue per automation outcome (#1238).
pub(in super::super) fn run_issues(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.first().map(String::as_str) == Some("apply") {
        return run_issue_set_apply(parsed);
    }
    if parsed.positional.first().map(String::as_str) == Some("sub-issue") {
        return run_sub_issue(parsed);
    }
    match parsed.positional.first().map(String::as_str) {
        Some("upsert") if parsed.positional.len() == 1 => {}
        Some(other) if other != "upsert" => {
            return Err(UsageError::Message(format!(
                "unknown issues action {other:?}; expected upsert"
            )));
        }
        Some(_) => {
            return Err(UsageError::Message(
                "issues upsert takes no positional arguments".into(),
            ));
        }
        None => {
            return Err(UsageError::Message(
                "issues requires an action: upsert".into(),
            ));
        }
    }
    let repository = parsed
        .repository
        .clone()
        .ok_or_else(|| UsageError::Message("issues upsert requires --repo <owner/name>".into()))?;
    let fingerprint = parsed
        .fingerprint
        .clone()
        .ok_or_else(|| UsageError::Message("issues upsert requires --fingerprint <key>".into()))?;
    if !parsed.resolve && parsed.title.is_none() {
        return Err(UsageError::Message(
            "issues upsert requires --title unless --resolve is given".into(),
        ));
    }
    let body = match parsed.body_file.as_ref() {
        Some(path) => {
            let metadata = std::fs::metadata(path).map_err(|error| {
                UsageError::Message(format!(
                    "cannot read --body-file {}: {error}",
                    path.display()
                ))
            })?;
            if metadata.len() > 1024 * 1024 {
                return Err(UsageError::Message(format!(
                    "--body-file {} is larger than 1 MiB",
                    path.display()
                )));
            }
            Some(std::fs::read_to_string(path).map_err(|error| {
                UsageError::Message(format!(
                    "cannot read --body-file {}: {error}",
                    path.display()
                ))
            })?)
        }
        None if parsed.resolve => None,
        None => {
            return Err(UsageError::Message(
                "issues upsert requires --body-file unless --resolve is given".into(),
            ));
        }
    };
    let request = crate::OutcomeIssueRequest {
        repository,
        fingerprint,
        title: parsed.title.clone().unwrap_or_default(),
        body,
        labels: parsed.labels.clone(),
        resolve: parsed.resolve,
    };
    let cwd = std::env::current_dir().map_err(|error| UsageError::Message(error.to_string()))?;
    let repo = crate::GitRepo::discover(&cwd)?;
    let mut broker = match parsed.session {
        Some(_) => Some(open_broker(parsed.read_only_snapshot)?),
        None => None,
    };
    let coordinated = broker.as_mut().zip(parsed.session);
    let outcome = crate::upsert_outcome_issue_for_repository(&repo, &request, coordinated)
        .map_err(|error| UsageError::Exit {
            message: format!("{}: {error}", error.code()),
            code: 1,
        })?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&outcome)?);
    } else {
        out!("{}", outcome.message);
        if let Some(url) = outcome.issue_url.as_deref() {
            out!("Issue: {url}");
        }
    }
    if outcome.action == crate::OutcomeIssueAction::Refused {
        return Err(UsageError::Exit {
            message: format!("{}: {}", outcome.code.unwrap_or("refused"), outcome.message),
            code: 3,
        });
    }
    Ok(())
}
