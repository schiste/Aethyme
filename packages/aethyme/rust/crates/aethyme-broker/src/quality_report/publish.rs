//! Planning and publishing a report.

use super::*;

pub fn plan_quality_report(
    report: &QualityReport,
    facts: &QualityReportPublicationFacts,
) -> Result<QualityReportPublicationPlan, QualityReportError> {
    report.validate()?;
    if report.repository != facts.repository {
        return Err(QualityReportError::ProvenanceMismatch(format!(
            "report repository {} differs from pull request repository {}",
            report.repository, facts.repository
        )));
    }
    if report.pull_request != facts.pull_request {
        return Err(QualityReportError::ProvenanceMismatch(format!(
            "report pull request {} differs from requested pull request {}",
            report.pull_request, facts.pull_request
        )));
    }
    if report.revision != facts.head_revision {
        return Err(QualityReportError::ProvenanceMismatch(format!(
            "report revision {} differs from pull request head {}",
            report.revision, facts.head_revision
        )));
    }
    if report.base_revision != facts.base_revision {
        return Err(QualityReportError::ProvenanceMismatch(format!(
            "report base revision {} differs from pull request base {}",
            report.base_revision, facts.base_revision
        )));
    }

    let body = merge_quality_report_section(
        facts
            .owned_comment
            .as_ref()
            .map(|comment| comment.body.as_str()),
        report,
    );
    let action = match &facts.owned_comment {
        Some(comment) if comment.body.trim() == body.trim() => None,
        Some(comment) => Some(QualityReportPublicationAction::UpdateComment {
            comment_id: comment.id,
            body,
        }),
        None => Some(QualityReportPublicationAction::CreateComment { body }),
    };
    let explanation = if report.status.is_neutral() {
        "publishes a neutral quality report; it cannot certify or replace CI".into()
    } else if report.totals.failed > 0 {
        "publishes a completed report with failing gates; it is not a green verdict".into()
    } else if action.is_none() {
        "the exact report is already published; no GitHub write is needed".into()
    } else {
        "publishes the validated report as an advisory pull-request summary".into()
    };
    Ok(QualityReportPublicationPlan {
        report_digest: report.provenance.report_digest.clone(),
        status: report.status,
        action,
        explanation,
    })
}

pub fn publish_quality_report(
    plan: &QualityReportPublicationPlan,
    pull_request: i64,
    publisher: &mut dyn QualityReportPublisher,
) -> Result<QualityReportPublicationReceipt, QualityReportError> {
    let Some(action) = &plan.action else {
        return Ok(QualityReportPublicationReceipt {
            report_digest: plan.report_digest.clone(),
            action: "noop".into(),
            external_id: None,
        });
    };
    let (action_name, external_id) = match action {
        QualityReportPublicationAction::CreateComment { body } => (
            "create_comment",
            publisher
                .create_comment(pull_request, body)
                .map_err(QualityReportError::Provider)?,
        ),
        QualityReportPublicationAction::UpdateComment { comment_id, body } => (
            "update_comment",
            publisher
                .update_comment(*comment_id, body)
                .map_err(QualityReportError::Provider)?,
        ),
    };
    Ok(QualityReportPublicationReceipt {
        report_digest: plan.report_digest.clone(),
        action: action_name.into(),
        external_id: Some(external_id),
    })
}
