//! Blast radius and activation.

use super::*;

pub(super) fn risk_area(area: &RiskArea) -> String {
    match area {
        RiskArea::Auth => "auth".to_string(),
        RiskArea::Permissions => "permissions".to_string(),
        RiskArea::Secrets => "secrets".to_string(),
        RiskArea::Migrations => "migrations".to_string(),
        RiskArea::Infra => "infra".to_string(),
        RiskArea::Billing => "billing".to_string(),
        RiskArea::SharedCore => "shared-core".to_string(),
        RiskArea::Destructive => "destructive".to_string(),
        RiskArea::UserDefined(value) => value.clone(),
    }
}

pub(super) fn risk_level(level: &RiskLevel) -> &'static str {
    match level {
        RiskLevel::Low => "low",
        RiskLevel::Medium => "medium",
        RiskLevel::High => "high",
    }
}

pub(super) fn file_role(role: &FileRole) -> &'static str {
    match role {
        FileRole::Source => "source",
        FileRole::Test => "test",
        FileRole::Doc => "doc",
        FileRole::Config => "config",
        FileRole::Asset => "asset",
        FileRole::Generated => "generated",
        FileRole::Binary => "binary",
        FileRole::Cache => "cache",
        FileRole::Unknown => "unknown",
    }
}

pub(super) fn graph_node_kind(kind: &GraphNodeKind) -> &'static str {
    match kind {
        GraphNodeKind::Repo => "repo",
        GraphNodeKind::Area => "area",
        GraphNodeKind::Directory => "directory",
        GraphNodeKind::File => "file",
        GraphNodeKind::Class => "class",
        GraphNodeKind::Function => "function",
        GraphNodeKind::Doc => "doc",
        GraphNodeKind::Config => "config",
        GraphNodeKind::BehaviorTestSurface => "behavior_test_surface",
        GraphNodeKind::CliSurface => "cli_surface",
        GraphNodeKind::CredentialOperation => "credential_operation",
        GraphNodeKind::JobSurface => "job_surface",
        GraphNodeKind::MiddlewareInstallation => "middleware_installation",
        GraphNodeKind::ProxySurface => "proxy_surface",
        GraphNodeKind::QueueSurface => "queue_surface",
        GraphNodeKind::RouteSurface => "route_surface",
        GraphNodeKind::WebhookSurface => "webhook_surface",
        GraphNodeKind::WorkerSurface => "worker_surface",
    }
}
