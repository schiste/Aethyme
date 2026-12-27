//! The validation and parallel work dimensions.

use super::*;

pub(super) fn validation_dimension(gates: &GateInspection) -> ReadinessDimension {
    match gates {
        GateInspection::Missing => dimension_with(
            ReadinessDimensionId::Validation,
            ReadinessState::Limited,
            "no validation gates are configured; operation is conflict-only",
            Vec::new(),
            vec![action(
                "Draft repository validation gates for review",
                Some("aethyme broker advanced gates draft"),
            )],
        ),
        GateInspection::Draft { total } => dimension_with(
            ReadinessDimensionId::Validation,
            ReadinessState::Limited,
            "validation gates are an unreviewed generated draft",
            vec![evidence(
                "gate-count",
                format!("{total} drafted gate(s); reviewed = false"),
            )],
            vec![action(
                "Review every generated command and trigger, then set reviewed = true",
                None,
            )],
        ),
        GateInspection::Ready { total, cheap } => dimension_with(
            ReadinessDimensionId::Validation,
            if *cheap > 0 {
                ReadinessState::Ready
            } else {
                ReadinessState::Limited
            },
            if *cheap > 0 {
                "validation gates include a cheap feedback lane"
            } else {
                "validation gates exist but no cheap feedback lane was identified"
            },
            vec![
                evidence("gate-count", format!("{total} configured gate(s)")),
                evidence("cheap-gate-count", format!("{cheap} cheap gate(s)")),
            ],
            if *cheap > 0 {
                Vec::new()
            } else {
                vec![action("Add a low-cost gate for fast agent feedback", None)]
            },
        ),
        GateInspection::Invalid(reason) => dimension_with(
            ReadinessDimensionId::Validation,
            ReadinessState::NotReady,
            "validation gate configuration is invalid",
            vec![evidence("gate-configuration", reason.clone())],
            vec![action("Repair .aethyme/gates.toml", None)],
        ),
    }
}

pub(super) fn parallel_dimension(
    broker: &BrokerStateInspection,
    gates: &GateInspection,
    preparation: &PreparationInspection,
) -> ReadinessDimension {
    if !matches!(broker, BrokerStateInspection::Ready { .. }) {
        return dimension_with(
            ReadinessDimensionId::ParallelExecution,
            match broker {
                BrokerStateInspection::Inaccessible(_) => ReadinessState::Unknown,
                BrokerStateInspection::Invalid(_) => ReadinessState::NotReady,
                BrokerStateInspection::Missing | BrokerStateInspection::Ready { .. } => {
                    ReadinessState::Limited
                }
            },
            "parallel execution cannot be fully established without healthy broker state",
            Vec::new(),
            Vec::new(),
        );
    }
    if !matches!(gates, GateInspection::Ready { .. }) {
        return dimension_with(
            ReadinessDimensionId::ParallelExecution,
            ReadinessState::NotReady,
            "parallel validation requires valid gate definitions",
            Vec::new(),
            Vec::new(),
        );
    }
    match preparation {
        PreparationInspection::Missing => {
            return dimension_with(
                ReadinessDimensionId::ParallelExecution,
                ReadinessState::NotReady,
                "fresh worktrees are not proven ready to execute repository gates",
                vec![evidence(
                    "dependency-preparation",
                    "validation gates exist but .aethyme/prepare.toml is not declared",
                )],
                vec![action(
                    "Declare reproducible dependency preparation for isolated worktrees",
                    Some("aethyme init"),
                )],
            );
        }
        PreparationInspection::Invalid(reason) => {
            return dimension_with(
                ReadinessDimensionId::ParallelExecution,
                ReadinessState::NotReady,
                "dependency preparation policy is invalid",
                vec![evidence("dependency-preparation", reason.clone())],
                vec![action("Repair .aethyme/prepare.toml", None)],
            );
        }
        PreparationInspection::Ready { .. } => {}
    }
    let host_path = match default_host_resource_db_path() {
        Ok(path) => path,
        Err(error) => {
            return dimension_with(
                ReadinessDimensionId::ParallelExecution,
                ReadinessState::Unknown,
                "host resource coordination location is unavailable",
                vec![evidence("host-state", error.to_string())],
                Vec::new(),
            );
        }
    };
    match std::fs::symlink_metadata(&host_path) {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let PreparationInspection::Ready { steps, hook_steps } = preparation else {
                unreachable!()
            };
            dimension_with(
                ReadinessDimensionId::ParallelExecution,
                ReadinessState::Ready,
                "isolated worktree preparation and lazy host coordination are available",
                vec![
                    evidence(
                        "dependency-preparation",
                        format!("{steps} declared step(s); {hook_steps} required by hooks"),
                    ),
                    evidence(
                        "host-state",
                        "the first resource-aware gate run will initialize host coordination",
                    ),
                ],
                Vec::new(),
            )
        }
        Err(error) => dimension_with(
            ReadinessDimensionId::ParallelExecution,
            ReadinessState::Unknown,
            "host resource state is inaccessible",
            vec![evidence("host-state", error.to_string())],
            Vec::new(),
        ),
        Ok(metadata) if !metadata.is_file() => dimension_with(
            ReadinessDimensionId::ParallelExecution,
            ReadinessState::NotReady,
            "host resource state is not a regular file",
            Vec::new(),
            Vec::new(),
        ),
        Ok(_) => match HostResourceCoordinator::open_read_only(&host_path) {
            Ok(_) => {
                let PreparationInspection::Ready { steps, hook_steps } = preparation else {
                    unreachable!()
                };
                dimension_with(
                    ReadinessDimensionId::ParallelExecution,
                    ReadinessState::Ready,
                    "isolated worktree preparation and host resource coordination are available",
                    vec![evidence(
                        "dependency-preparation",
                        format!("{steps} declared step(s); {hook_steps} required by hooks"),
                    )],
                    Vec::new(),
                )
            }
            Err(error) => dimension_with(
                ReadinessDimensionId::ParallelExecution,
                ReadinessState::Unknown,
                "host resource state could not be opened read-only",
                vec![evidence("host-state", error.to_string())],
                Vec::new(),
            ),
        },
    }
}
