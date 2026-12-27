//! Planning which workspaces to forget.

use super::*;

impl JjOrphanWorkspaceReport {
    pub(super) fn keep(&mut self, reason: &'static str) {
        *self.kept_by_reason.entry(reason.to_string()).or_default() += 1;
    }
}

/// Judge every listed workspace. Any workspace on an unmounted volume
/// skips the pass: nothing is an orphan then.
pub(crate) fn plan(
    workspaces: &[RecordedWorkspace],
    probe: &impl Probe,
    report: &mut JjOrphanWorkspaceReport,
) {
    let _span = crate::phase_telemetry::span("jj_orphan_workspace_judge");
    report.examined = workspaces.len();
    for workspace in workspaces {
        match (judge(workspace, probe), workspace.root.as_ref()) {
            (Verdict::Forget, Some(path)) => report.orphans.push(JjOrphanWorkspace {
                name: workspace.name.clone(),
                path: path.clone(),
            }),
            (Verdict::Forget, None) => report.keep("no_recorded_path"),
            (Verdict::Keep(reason), _) => report.keep(reason),
        }
    }
    if report.kept_by_reason.contains_key("volume_unmounted") {
        report.skipped = Some("volume_unmounted".into());
        report.orphans.clear();
    }
}

impl Fresh {
    pub(crate) fn new(workspaces: Vec<RecordedWorkspace>, owned: Vec<PathBuf>) -> Self {
        Self {
            listing: workspaces
                .into_iter()
                .map(|workspace| (workspace.name, workspace.root))
                .collect(),
            owned: HostProbe::new(owned),
        }
    }
}
