//! `broker report`.

use super::*;

pub(in super::super) fn run_report(parsed: Parsed) -> Result<(), UsageError> {
    match parsed.positional.first().map(String::as_str) {
        Some("capture") if parsed.positional.len() == 1 => {
            if parsed.stdout && parsed.output.is_some() {
                return Err(UsageError::Message(
                    "--stdout and --output are mutually exclusive".into(),
                ));
            }
            if parsed.stdout && parsed.json {
                return Err(UsageError::Message(
                    "--stdout already emits the JSON report; do not combine it with --json".into(),
                ));
            }
            let kind = crate::ReportKind::parse(
                parsed
                    .kind
                    .as_deref()
                    .ok_or(UsageError::Message("report capture requires --kind".into()))?,
            )?;
            let title = parsed.title.as_deref().ok_or(UsageError::Message(
                "report capture requires --title".into(),
            ))?;
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let selected_session = if let Some(session_id) = parsed.session {
                Some(session_id)
            } else {
                let cwd = std::env::current_dir()
                    .map_err(|error| UsageError::Message(error.to_string()))?;
                let checkout = crate::GitRepo::discover(&cwd)?;
                let worktree = checkout.root().to_string_lossy();
                broker
                    .store()
                    .session_for_worktree(&worktree)?
                    .map(|session| session.id)
            };
            let prepared = crate::prepare_report(
                &mut broker,
                kind,
                title,
                selected_session,
                parsed.include_task,
                now_ms(),
            )?;
            if parsed.stdout {
                use std::io::Write;
                std::io::stdout()
                    .lock()
                    .write_all(&prepared.bytes)
                    .map_err(|error| UsageError::Message(error.to_string()))?;
                eprintln!("SHA-256: {}", prepared.sha256);
            } else {
                let result = crate::write_report_atomic(
                    broker.main_root(),
                    parsed.output.as_deref(),
                    &prepared,
                )?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&result)?);
                } else {
                    out!(
                        "Captured {} report: {}",
                        kind.as_str(),
                        result.path.as_deref().unwrap_or("-")
                    );
                    out!("SHA-256: {}", result.sha256);
                    out!("Review this local report before any later filing step.");
                }
            }
            Ok(())
        }
        Some("list") if parsed.positional.len() == 1 => {
            let main_root = report_main_root()?;
            let report = crate::list_reports(&main_root)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else if report.reports.is_empty() && report.invalid.is_empty() {
                out!("No captured reports.");
            } else {
                if report.reports.is_empty() {
                    out!("No valid captured reports.");
                } else {
                    out!(
                        "CAPTURED_AT    KIND          STATE     VERSION          DIGEST       PATH"
                    );
                    for item in &report.reports {
                        out!(
                            "{:<14} {:<13} {:<9} {:<16} {:<12} {}",
                            item.captured_at,
                            item.kind.as_str(),
                            match item.filing_state {
                                crate::ReportFilingState::Unfiled => "unfiled",
                                crate::ReportFilingState::Filed => "filed",
                            },
                            item.version,
                            &item.digest[..12],
                            item.path,
                        );
                    }
                }
                for invalid in &report.invalid {
                    eprintln!("Invalid report {}: {}", invalid.path, invalid.error);
                }
            }
            Ok(())
        }
        Some("show") if parsed.positional.len() == 2 => {
            let main_root = report_main_root()?;
            let inspection =
                crate::show_report(&main_root, PathBuf::from(&parsed.positional[1]).as_path())?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&inspection)?);
            } else {
                out!("Report: {}", inspection.summary.path);
                out!("  title: {}", inspection.summary.title);
                out!("  captured at: {}", inspection.summary.captured_at);
                out!("  kind: {}", inspection.summary.kind.as_str());
                out!("  version: {}", inspection.summary.version);
                out!("  digest: {}", inspection.summary.digest);
                out!(
                    "  filing state: {}",
                    match inspection.summary.filing_state {
                        crate::ReportFilingState::Unfiled => "unfiled",
                        crate::ReportFilingState::Filed => "filed",
                    }
                );
                out!("\n{}", serde_json::to_string_pretty(&inspection.report)?);
            }
            Ok(())
        }
        Some("render") if parsed.positional.len() == 2 => {
            let main_root = report_main_root()?;
            let form = parsed.form.as_deref().ok_or(UsageError::Message(
                "report render requires --form <form.yml>".into(),
            ))?;
            let rendered = crate::render_issue_form(
                &main_root,
                PathBuf::from(&parsed.positional[1]).as_path(),
                form,
            )?;
            if let Some(output) = parsed.output.as_deref() {
                let written = crate::write_issue_form_render_atomic(&main_root, output, &rendered)?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&written)?);
                } else {
                    out!("Rendered reviewed report: {}", written.path);
                    out!("SHA-256: {}", written.sha256);
                    if !written.valid {
                        out!(
                            "Edit the required unfilled sections before filing: {}",
                            written.missing_required.join(", ")
                        );
                    }
                }
            } else if parsed.json {
                out!("{}", serde_json::to_string_pretty(&rendered)?);
            } else {
                print!("{}", rendered.markdown);
                eprintln!("Issue title: {}", rendered.issue_title);
                eprintln!("Report SHA-256: {}", rendered.report_digest);
            }
            if rendered.valid {
                Ok(())
            } else {
                Err(UsageError::Exit {
                    message: format!(
                        "required issue-form fields remain unfilled: {}",
                        rendered.missing_required.join(", ")
                    ),
                    code: 1,
                })
            }
        }
        Some("file") if parsed.positional.len() == 2 => {
            let repository = parsed.repository.as_deref().ok_or(UsageError::Message(
                "report file requires --repo <owner/name>".into(),
            ))?;
            let confirmation = parsed.confirm.as_deref().ok_or(UsageError::Message(
                "report file requires --confirm <sha256>".into(),
            ))?;
            let cwd = std::env::current_dir()
                .map_err(|error| UsageError::Message(error.to_string()))?;
            let checkout = crate::GitRepo::discover(&cwd)?;
            let worktree = checkout.root().to_string_lossy();
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let session = broker
                .store()
                .session_for_worktree(&worktree)?
                .ok_or(UsageError::Message(
                    "report file requires a broker session for the current worktree; run `aethyme broker start --adopt --task \"File reviewed report\" --short-name \"<short name>\"` first".into(),
                ))?;
            let filed = crate::file_reviewed_report(
                &mut broker,
                session.id,
                PathBuf::from(&parsed.positional[1]).as_path(),
                repository,
                confirmation,
            )?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&filed)?);
            } else {
                match filed.state {
                    crate::ReportFileState::Filed => {
                        out!(
                            "Filed {} as {}#{}",
                            filed.path,
                            filed.repository,
                            filed.issue_number.unwrap_or_default()
                        );
                        if let Some(url) = filed.issue_url.as_deref() {
                            out!("Issue: {url}");
                        }
                        out!("Operation: {}", filed.operation_id);
                    }
                    crate::ReportFileState::ReconciliationRequired => {
                        out!(
                            "Report filing outcome is unknown (operation {}).",
                            filed.operation_id
                        );
                    }
                }
            }
            if filed.state == crate::ReportFileState::ReconciliationRequired {
                let operation = broker
                    .store()
                    .coordinated_operation(filed.operation_id)?
                    .ok_or_else(|| {
                        UsageError::Message(format!(
                            "coordinated operation {} disappeared before recovery guidance could be rendered",
                            filed.operation_id
                        ))
                    })?;
                return Err(UsageError::Exit {
                    message: crate::UnknownOutcomeRecovery::from_operation(&operation).to_string(),
                    code: 1,
                });
            }
            Ok(())
        }
        Some("capture" | "list" | "show" | "render" | "file") => Err(UsageError::Message(
            "invalid report arguments; expected capture, list, show <filename>, render <filename> --form <form.yml> [--output <name>.issue.md], or file <path> --repo <owner/name> --confirm <sha256>".into(),
        )),
        Some(other) => Err(UsageError::Message(format!(
            "unknown report action {other:?}; expected capture, list, show, render, or file"
        ))),
        None => Err(UsageError::Message(
            "report requires an action: capture, list, show, render, or file".into(),
        )),
    }
}

pub(in super::super) fn report_main_root() -> Result<PathBuf, UsageError> {
    let cwd = std::env::current_dir().map_err(|error| UsageError::Message(error.to_string()))?;
    let repo = crate::GitRepo::discover(&cwd)?;
    Ok(repo.main_root()?)
}
