//! Recording what a session says it will work on.

use super::*;

/// Record what a new session says it will work on, and say what happened.
///
/// Parsed here so a malformed `--claim` fails before the session exists rather
/// than leaving one half-described. Reported in the same breath because a
/// silent capture would make "no collisions" and "nothing recorded"
/// indistinguishable.
pub(super) fn capture_declared_scopes(
    broker: &mut crate::Broker,
    session_id: i64,
    task: Option<&str>,
    declared: &[String],
    quiet: bool,
) -> Result<SessionScopeOutput, UsageError> {
    let mut parsed = Vec::with_capacity(declared.len());
    for text in declared {
        let (kind, value, operation) =
            crate::parse_scope_argument(text).map_err(UsageError::Message)?;
        parsed.push((kind, value, operation));
    }
    let report = broker.capture_session_scopes(session_id, &parsed, task)?;
    let (scope_overlaps, scope_overlaps_warning) = if report.declared > 0 || report.derived > 0 {
        match broker.scope_overlaps_snapshot() {
            Ok(overlaps) => (
                Some(
                    overlaps
                        .into_iter()
                        .filter(|overlap| {
                            overlap.session_a == session_id || overlap.session_b == session_id
                        })
                        .collect(),
                ),
                None,
            ),
            Err(error) => (None, Some(error.to_string())),
        }
    } else if let Some(reason) = &report.degraded {
        (None, Some(reason.clone()))
    } else {
        (Some(Vec::new()), None)
    };

    if !quiet {
        if report.declared > 0 || report.derived > 0 {
            out!(
                "Scope: {} declared, {} derived from the task",
                report.declared,
                report.derived
            );
            if let Some(overlaps) = &scope_overlaps {
                for overlap in overlaps {
                    let other = if overlap.session_a == session_id {
                        overlap.session_b
                    } else {
                        overlap.session_a
                    };
                    out!(
                        "  {} with session {}: {}",
                        overlap.severity.as_str(),
                        other,
                        overlap.explanation
                    );
                    out!("    {}", overlap.suggestion);
                }
                if overlaps.is_empty() {
                    out!("  no other live session names these targets");
                }
            } else if let Some(warning) = &scope_overlaps_warning {
                out!("  scope overlaps unavailable: {warning}");
            }
        } else if let Some(reason) = &report.degraded {
            // Never let an empty scope set read as a clean bill of health.
            out!("Scope: none recorded — {reason}");
        }
    }
    if !quiet && let Some(context) = &report.task_context {
        if !context.paths.is_empty() {
            out!("Suggested starting paths: {:?}", context.paths);
        }
        for anchor in &context.source_anchors {
            let source = &anchor.source;
            out!(
                "Start at {}:{} ({})",
                source.path,
                source.line,
                source.symbol
            );
            for caller in &anchor.callers {
                out!(
                    "  Caller at {}:{} ({})",
                    caller.path,
                    caller.line,
                    caller.symbol
                );
            }
        }
        for result in &context.observed_baseline {
            out!(
                "Last observed baseline {} {} (run {})",
                result.gate,
                result.status.as_str(),
                result.run_id
            );
        }
        if let Some(gates) = &context.suggested_gates
            && !gates.is_empty()
        {
            out!("Suggested gates: {gates:?}");
        }
    }
    let knowledge_context =
        crate::agent_hook::knowledge::start::command(broker, session_id, declared, task);
    if !quiet && let Some(text) = knowledge_context.as_ref().and_then(|k| k["text"].as_str()) {
        out!("{text}");
    }
    Ok(SessionScopeOutput {
        knowledge_context,
        scope_overlaps,
        scope_overlaps_warning,
        task_context: report.task_context,
        semantic_patch: None,
        semantic_patch_warning: None,
    })
}
