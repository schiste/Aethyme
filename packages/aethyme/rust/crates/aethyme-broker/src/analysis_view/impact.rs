//! Explaining impact.

use super::*;

impl ViewReader {
    /// Files whose symbols call, import or reference anything in
    /// `changed_paths`, transitively, visiting at most `budget` symbols.
    pub fn explain_impact(
        &self,
        changed_paths: &[&str],
        budget: usize,
    ) -> Result<AnalysisEnvelope, ViewError> {
        let _response =
            crate::collaboration_sensitive::response_use_for_project_dir(&self.project_dir)?;
        let facts = self.facts()?;
        let mut paths: Vec<&str> = changed_paths.to_vec();
        paths.sort_unstable();
        paths.dedup();
        let mut seen: BTreeSet<NodeId> = BTreeSet::new();
        let mut queue: VecDeque<NodeId> = VecDeque::new();
        for path in &paths {
            for id in facts.by_file.get(*path).into_iter().flatten() {
                if seen.insert(id.clone()) {
                    queue.push_back(id.clone());
                }
            }
        }
        let mut truncated = false;
        let mut impacted = BTreeSet::new();
        while let Some(id) = queue.pop_front() {
            for (source, _) in facts.incoming.get(&id).into_iter().flatten() {
                if seen.contains(source) {
                    continue;
                }
                if seen.len() >= budget {
                    truncated = true;
                    break;
                }
                seen.insert(source.clone());
                if let Some(file) = facts.file_of.get(source)
                    && !paths.contains(&file.as_str())
                {
                    impacted.insert(file.clone());
                }
                queue.push_back(source.clone());
            }
        }
        let changed_paths: Vec<String> = paths.iter().map(|path| (*path).to_string()).collect();
        let changed_paths_digest = crate::graph_impact::diff_digest(&changed_paths);
        let result = object([(
            "impacted",
            Value::Array(impacted.iter().map(|file| text(file)).collect()),
        )]);
        Ok(self.envelope(
            Operation::ExplainImpact,
            Subject::ChangedPaths(changed_paths_digest),
            Some(Subject::Snapshot(self.snapshot()?)),
            Answer {
                complete: self.manifest.state == ViewState::Ready,
                truncated,
                gaps: self.view_gaps(),
                result,
            },
        ))
    }
}
