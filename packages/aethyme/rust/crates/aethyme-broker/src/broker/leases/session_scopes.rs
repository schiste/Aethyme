//! Scope overlaps and the capture of session scopes.

use super::*;

impl Broker {
    /// Collisions between what live sessions say they will work on.
    ///
    /// Read-only and independent of leases: a scope exists before any edit, so
    /// this reports pairs that no diff has revealed yet.
    pub fn scope_overlaps_snapshot(&self) -> Result<Vec<crate::ScopeOverlap>, BrokerOpError> {
        Ok(crate::detect_scope_overlaps(
            &self.store.active_session_scopes()?,
        ))
    }

    /// Record what a session says it will work on.
    ///
    /// `declared` is what the operator stated; anything the task text implies
    /// is derived from the graph and recorded separately, so a reader can tell
    /// an assertion from an inference. Derivation is best-effort by design:
    /// graph state is repository opt-in, and a session must still start on a
    /// repository that has none. When it is unavailable the reason is returned
    /// rather than swallowed, so the caller can say why nothing was derived.
    pub fn capture_session_scopes(
        &mut self,
        session_id: i64,
        declared: &[(crate::ScopeKind, String, crate::ScopeOperation)],
        task: Option<&str>,
    ) -> Result<ScopeCaptureReport, BrokerOpError> {
        let mut rows: Vec<(
            crate::ScopeKind,
            String,
            crate::ScopeOperation,
            crate::ScopeSource,
        )> = declared
            .iter()
            .map(|(kind, value, operation)| {
                (
                    *kind,
                    value.clone(),
                    *operation,
                    crate::ScopeSource::Declared,
                )
            })
            .collect();
        let declared_count = rows.len();

        let task_context = match task {
            Some(text) if !text.trim().is_empty() => {
                let session = self.store.session(session_id)?;
                session
                    .adopted_head
                    .as_deref()
                    .or(session.diff_base.as_deref())
                    .ok_or_else(|| "session has no recorded checkout commit".to_string())
                    .and_then(|commit| {
                        derive_task_context(
                            &self.store,
                            self.main_root(),
                            Path::new(&session.worktree_path),
                            commit,
                            text,
                        )
                    })
            }
            _ => Err("session has no task text".to_string()),
        };
        let (mut task_context, degraded) = match task_context {
            Ok(context) => (Some(context), None),
            Err(reason) => (None, Some(reason)),
        };
        let derived = task_context
            .as_ref()
            .map_or(&[][..], |context| context.symbols.as_slice());
        let already: std::collections::HashSet<String> =
            rows.iter().map(|(_, value, _, _)| value.clone()).collect();
        let derived_count = derived
            .iter()
            .filter(|value| !already.contains(*value))
            .count();
        for value in derived {
            if already.contains(value) {
                continue;
            }
            rows.push((
                crate::ScopeKind::Symbol,
                value.clone(),
                crate::ScopeOperation::Unknown,
                crate::ScopeSource::Derived,
            ));
        }

        if !rows.is_empty() {
            self.store.record_session_scopes(session_id, &rows)?;
        }
        if let Some(context) = &mut task_context {
            context.bound_for_output();
        }
        Ok(ScopeCaptureReport {
            declared: declared_count,
            derived: derived_count,
            degraded,
            task_context,
        })
    }
}
