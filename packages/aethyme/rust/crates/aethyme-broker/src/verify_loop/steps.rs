//! The verify loop of the broker.

use super::*;

impl Broker {
    /// One-command broker verification for operators: snapshot the
    /// integration branch, run the disposable smoke, run doctor, run the
    /// broker test suite when this is an Aethyme source checkout, then
    /// report whether integration moved during the run.
    pub fn verify_loop(&mut self) -> Result<VerifyLoopReport, BrokerOpError> {
        let source_root = self.main_root().to_path_buf();
        self.verify_loop_from(&source_root)
    }

    /// Same as [`Self::verify_loop`], but lets the CLI pass the checkout
    /// it was invoked from. In a linked worktree the broker state lives in
    /// the main checkout, while the source being verified is the current
    /// worktree.
    pub fn verify_loop_from(
        &mut self,
        source_root: &Path,
    ) -> Result<VerifyLoopReport, BrokerOpError> {
        let (integration_branch, tested_integration_head) = self.integration_head()?;
        let mut steps = Vec::new();
        steps.push(VerifyLoopStep {
            name: "integration-start",
            status: VerifyLoopStepStatus::Pass,
            detail: format!(
                "{} @ {}",
                integration_branch,
                short_commit(&tested_integration_head)
            ),
            duration_ms: 0,
        });

        let quick_start = now_ms();
        let (quick_test, quick_test_error, quick_status, quick_detail) =
            match crate::run_broker_quick_test(crate::QuickTestMode::Generic) {
                Ok(report) => {
                    let status = if report.ok && !report.skipped {
                        VerifyLoopStepStatus::Pass
                    } else if report.skipped {
                        VerifyLoopStepStatus::Skip
                    } else {
                        VerifyLoopStepStatus::Fail
                    };
                    let detail = report.message.clone();
                    (Some(report), None, status, detail)
                }
                Err(err) => (
                    None,
                    Some(err.to_string()),
                    VerifyLoopStepStatus::Fail,
                    err.to_string(),
                ),
            };
        steps.push(VerifyLoopStep {
            name: "quick-test",
            status: quick_status,
            detail: quick_detail,
            duration_ms: now_ms().saturating_sub(quick_start),
        });

        let doctor_start = now_ms();
        let (doctor, doctor_error, doctor_status, doctor_detail) = match self.doctor() {
            Ok(report) => {
                let status = if report.healthy() {
                    VerifyLoopStepStatus::Pass
                } else {
                    VerifyLoopStepStatus::Fail
                };
                let detail = if report.healthy() {
                    "doctor healthy".to_string()
                } else {
                    format!("doctor found problems: {}", report.version.status.as_str())
                };
                (Some(report), None, status, detail)
            }
            Err(err) => (
                None,
                Some(err.to_string()),
                VerifyLoopStepStatus::Fail,
                err.to_string(),
            ),
        };
        steps.push(VerifyLoopStep {
            name: "doctor",
            status: doctor_status,
            detail: doctor_detail,
            duration_ms: now_ms().saturating_sub(doctor_start),
        });

        let source_tests = run_source_tests(source_root);
        steps.push(VerifyLoopStep {
            name: "source-tests",
            status: source_tests.status,
            detail: source_tests.summary.clone(),
            duration_ms: source_tests.duration_ms,
        });

        let (_, current_integration_head) = self.integration_head()?;
        let integration_moved = tested_integration_head != current_integration_head;
        let stability_status = if integration_moved {
            VerifyLoopStepStatus::Fail
        } else {
            VerifyLoopStepStatus::Pass
        };
        let stability_detail = if integration_moved {
            format!(
                "tested old tip {}; current tip {}; rerun needed",
                short_commit(&tested_integration_head),
                short_commit(&current_integration_head)
            )
        } else {
            format!(
                "integration stayed at {}",
                short_commit(&current_integration_head)
            )
        };
        steps.push(VerifyLoopStep {
            name: "integration-stability",
            status: stability_status,
            detail: stability_detail,
            duration_ms: 0,
        });

        let ok = !integration_moved
            && quick_status == VerifyLoopStepStatus::Pass
            && doctor_status == VerifyLoopStepStatus::Pass
            && source_tests.status.is_ok();
        let message = if ok {
            format!(
                "broker verify-loop passed for {} @ {}",
                integration_branch,
                short_commit(&tested_integration_head)
            )
        } else if integration_moved {
            format!(
                "broker verify-loop tested old tip {}; current tip {}; rerun needed",
                short_commit(&tested_integration_head),
                short_commit(&current_integration_head)
            )
        } else {
            "broker verify-loop found problems".to_string()
        };

        Ok(VerifyLoopReport {
            ok,
            integration_branch,
            tested_integration_head,
            current_integration_head,
            integration_moved,
            message,
            steps,
            quick_test,
            quick_test_error,
            doctor,
            doctor_error,
            source_tests,
        })
    }
}
