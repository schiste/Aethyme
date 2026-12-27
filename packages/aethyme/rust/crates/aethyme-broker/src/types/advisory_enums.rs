//! Stored strings for advisories and entry exposures.

use super::*;

text_enum!(AdvisoryDeliverySurface, "advisory_delivery_metrics.surface", {
    Status => "status",
    Command => "command",
    PostCommit => "post_commit",
    PreGate => "pre_gate",
    Inventory => "inventory",
});

text_enum!(AdvisoryAction, "advisory_delivery_metrics.action", {
    Acknowledged => "acknowledged",
    PublicationResolved => "publication_resolved",
});

text_enum!(AdvisorySeverity, "advisories.severity", {
    Info => "info",
    Warning => "warning",
    Critical => "critical",
});

// Delivery audience is part of the durable advisory contract. Session
// notices may use hook/command delivery; maintainer recommendations are
// restricted to explicit repository-quality inspection surfaces.
text_enum!(AdvisoryAudience, "advisories.audience", {
    Session => "session",
    Maintainer => "maintainer",
});

// Typed origin prevents renderers from inferring behavior from free-form
// identity prefixes.
text_enum!(AdvisoryProducer, "advisories.producer", {
    Coordination => "coordination",
    ConflictHistory => "conflict_history",
    GateReliabilityHistory => "gate_reliability_history",
    IsolationHistory => "isolation_history",
    ResourceHistory => "resource_history",
});

text_enum!(AdvisoryResolutionState, "advisories.resolution_state", {
    Outstanding => "outstanding",
    Acknowledged => "acknowledged",
    Suppressed => "suppressed",
    Resolved => "resolved",
});

text_enum!(EntryExposureState, "entry_path_exposures.state", {
    Outstanding => "outstanding",
    Resolved => "resolved",
    Expired => "expired",
});

text_enum!(EntryExposureResolutionKind, "entry_path_exposures.resolution_kind", {
    ShipVerified => "ship_verified",
    ExternalReconciliation => "external_reconciliation",
    Expired => "expired",
});
