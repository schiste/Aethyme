//! Finding references.

use super::*;

impl ViewReader {
    /// Every resolved reference (call, import, reference) to a symbol named
    /// `symbol`, at most `budget` of them. References that never resolved to
    /// a definition are counted as a gap, not dropped.
    pub fn find_references(
        &self,
        symbol: &str,
        budget: usize,
    ) -> Result<AnalysisEnvelope, ViewError> {
        let _response =
            crate::collaboration_sensitive::response_use_for_project_dir(&self.project_dir)?;
        let facts = self.facts()?;
        let named = |id: &NodeId| {
            facts
                .name_of
                .get(id)
                .is_some_and(|(_, name)| name.as_deref() == Some(symbol))
        };
        let mut references = BTreeSet::new();
        let mut unresolved = 0;
        for (target, sources) in &facts.incoming {
            if !named(target) {
                continue;
            }
            let is_placeholder = facts
                .name_of
                .get(target)
                .is_some_and(|(kind, _)| *kind == NodeKind::UnresolvedSymbol);
            for (source, kind) in sources {
                if is_placeholder {
                    unresolved += 1;
                    continue;
                }
                references.insert((
                    facts.file_of.get(source).cloned().unwrap_or_default(),
                    kind.name().to_string(),
                    facts.file_of.get(target).cloned().unwrap_or_default(),
                ));
            }
        }
        let truncated = references.len() > budget;
        let mut gaps = self.view_gaps();
        if unresolved > 0 {
            gaps.push(format!("unresolved_references:{unresolved}"));
        }
        let result = object([(
            "references",
            Value::Array(
                references
                    .iter()
                    .take(budget)
                    .map(|(from, kind, to)| {
                        object([("from", text(from)), ("kind", text(kind)), ("to", text(to))])
                    })
                    .collect(),
            ),
        )]);
        let complete = self.manifest.state == ViewState::Ready && unresolved == 0;
        Ok(self.envelope(
            Operation::FindReferences,
            Subject::Snapshot(self.snapshot()?),
            None,
            Answer {
                complete,
                truncated,
                gaps,
                result,
            },
        ))
    }
}
