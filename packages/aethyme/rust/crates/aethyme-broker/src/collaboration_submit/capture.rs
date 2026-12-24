//! Preparing and running the capture itself.

use super::*;

impl SubmitCapture {
    /// `None` when capture is off.
    pub(super) fn prepare(broker: &mut crate::Broker, session: i64) -> Option<Self> {
        let (setting, source) = setting(broker.main_root());
        let source = source.unwrap_or("working_copy");
        let (policy, project, ignored) = match setting {
            Setting::Off => return None,
            Setting::Unsupported { code, detail } => {
                return Some(Self {
                    policy: CapturePolicy::Required,
                    name: "unsupported",
                    source,
                    required: true,
                    prepared: Err(SubmitCaptureReport::new(
                        "unsupported",
                        source,
                        CaptureStatus::NotConfigured,
                    )
                    .problem(
                        code,
                        detail,
                        "fix [collaboration] in .aethyme/config.toml: capture = \"off\", \
                         \"advisory\" or \"required\" (or upgrade Aethyme)",
                    )),
                    ignored: Vec::new(),
                });
            }
            Setting::On {
                policy,
                project,
                ignored,
            } => (policy, project, ignored),
        };
        let name = policy.as_str();
        let prepared = match project {
            Err(detail) => {
                Err(
                    SubmitCaptureReport::new(name, source, CaptureStatus::NotConfigured).problem(
                        "no_project",
                        detail,
                        "set [collaboration] project = \"<key>\" in .aethyme/config.toml \
                     (1-64 lowercase letters, digits and '-'), or capture = \"off\"",
                    ),
                )
            }
            Ok(project) => match inputs(broker, session, project) {
                Ok(prepared) => Ok(prepared),
                Err(detail) => Err(
                    SubmitCaptureReport::new(name, source, CaptureStatus::Failed).problem(
                        "inputs_unavailable",
                        detail,
                        "check the session worktree, then resubmit",
                    ),
                ),
            },
        };
        Some(Self {
            policy,
            name,
            source,
            required: policy == CapturePolicy::Required,
            prepared,
            ignored,
        })
    }

    pub(super) fn worktree(&self) -> Option<&Path> {
        self.prepared
            .as_ref()
            .ok()
            .map(|prepared| prepared.worktree.as_path())
    }

    /// Capture `head` against `base_ref`. `wait` chooses between waiting for
    /// another holder of the operation lock and reporting `in_progress`.
    pub(super) fn run(
        &self,
        base_ref: &str,
        head: &str,
        wait: bool,
        open: &mut OpenStore<'_>,
    ) -> SubmitCaptureReport {
        let _span = crate::phase_telemetry::span("submit_collaboration_capture");
        let mut report = self.run_capture(base_ref, head, wait, open);
        report.ignored_settings = self.ignored.clone();
        report
    }

    fn run_capture(
        &self,
        base_ref: &str,
        head: &str,
        wait: bool,
        open: &mut OpenStore<'_>,
    ) -> SubmitCaptureReport {
        let prepared = match &self.prepared {
            Ok(prepared) => prepared,
            Err(report) => return report.clone(),
        };
        let fresh = |status| SubmitCaptureReport::new(self.name, self.source, status);
        let request = match request(prepared, base_ref, head, self.policy) {
            Ok(request) => request,
            Err(detail) => {
                return fresh(CaptureStatus::Failed).problem(
                    "inputs_unavailable",
                    detail,
                    "check the session worktree, then resubmit",
                );
            }
        };
        let mut report = fresh(CaptureStatus::Failed);
        report.operation_id = Some(request.operation_id.as_str().to_string());
        report.base_commit = Some(request.base.as_str().to_string());
        report.result_commit = Some(request.result.as_str().to_string());
        let mut store = match open(&prepared.project) {
            Ok(store) => store,
            Err(error) => {
                report.status = CaptureStatus::NotConfigured;
                return report.problem(
                    error.code(),
                    error.to_string(),
                    "fix the collaboration state location named in the detail, then resubmit",
                );
            }
        };
        let outcome = if wait {
            capture(&mut store, &request).map(Some)
        } else {
            try_capture(&mut store, &request)
        };
        match outcome {
            Ok(None) => {
                report.status = CaptureStatus::InProgress;
                report.problem(
                    "in_progress",
                    "another process is capturing this operation".into(),
                    "resubmit later to read its receipt",
                )
            }
            Ok(Some(CaptureOutcome::Acknowledged(receipt))) => {
                report.status = CaptureStatus::Acknowledged;
                report.receipt = Some(ReceiptReport::from(&receipt));
                report
            }
            Ok(Some(CaptureOutcome::Incomplete { code, detail, .. })) => {
                report.status = CaptureStatus::Incomplete;
                report.problem(
                    &code,
                    detail,
                    "make the full history and every object available (for example \
                     `git fetch --unshallow`), then resubmit; the same operation resumes",
                )
            }
            Err(error) => {
                report.status = if error.code() == "refused" {
                    CaptureStatus::Refused
                } else {
                    CaptureStatus::Failed
                };
                let next = if report.status == CaptureStatus::Refused {
                    "the source cannot be retained as it is (see detail); change it or set \
                     capture = \"off\" for this repository"
                } else {
                    "see the detail; resubmitting retries the same operation"
                };
                report.problem(error.code(), error.to_string(), next)
            }
        }
    }
}
