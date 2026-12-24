//! The labels a set of facts asks for.

use super::*;

/// Colour for a label kind. Fixed per kind rather than hashed, so the palette
/// stays legible and a label's colour never changes under an operator.
pub(super) fn label_color(kind: &str, value: &str) -> &'static str {
    match (kind, value) {
        ("risk", "critical" | "high") => "b60205",
        ("risk", "low" | "none") => "c2e0c6",
        ("risk", _) => "fbca04",
        ("size", "large") => "d93f0b",
        ("size", "trivial") => "c2e0c6",
        ("size", _) => "bfd4f2",
        ("area", _) => "0e8a16",
        ("surface", _) => "1d76db",
        ("review", _) => "5319e7",
        ("boundary", _) => "b60205",
        _ => "ededed",
    }
}

pub(super) fn label_description(kind: &str, value: &str) -> String {
    match kind {
        "area" => format!("Declared area: {value}"),
        "surface" => format!("Declared surface: {value}"),
        "risk" => format!("Risk: {value}"),
        "size" => format!("Change size: {value}"),
        "review" => format!("Review outstanding: {value}"),
        "boundary" => format!("Change boundary: {value}"),
        _ => format!("{kind}: {value}"),
    }
}

/// Labels the record implies, each with the kind it came from.
pub(super) fn desired_labels(
    policy: &PrProjectionPolicy,
    projection: &ReviewProjection,
) -> BTreeMap<String, (&'static str, String)> {
    let mut desired = BTreeMap::new();
    let mut add = |kind: &'static str, value: &str| {
        desired.insert(policy.label(kind, value), (kind, value.to_string()));
    };
    if policy.label_areas {
        for area in &projection.classification.areas {
            add("area", area);
        }
    }
    if policy.label_surfaces {
        for surface in &projection.classification.surfaces {
            add("surface", surface);
        }
    }
    if policy.label_risk {
        match (&projection.change, &projection.classification.risk) {
            (Some(change), _) => add("risk", &change.risk),
            (None, Some(risk)) => add("risk", risk),
            (None, None) => {}
        }
    }
    if policy.label_size
        && let Some(change) = &projection.change
    {
        add("size", change.tier.as_str());
    }
    // A crossed boundary is always labelled when projection is on: the label is
    // how a reviewer finds crossings, and `level = "off"` is the only way to
    // silence it.
    if let Some(boundary) = projection
        .change
        .as_ref()
        .and_then(|change| change.boundary.as_ref())
        && boundary.is_reportable()
        && boundary.status == crate::BoundaryStatus::Crossed
    {
        add(crate::boundaries::BOUNDARY_LABEL_KIND, "crossed");
    }
    if policy.label_reviews
        && projection
            .reviews
            .iter()
            .any(|review| review.state == ProjectedReviewState::Waived)
    {
        add("review", "waived");
    }
    if policy.label_reviews {
        for review in &projection.reviews {
            if review.state.outstanding() {
                add("review", &review.review_type);
            }
        }
    }
    for label in &projection.rule_labels {
        let name = format!("{}{label}", policy.label_prefix);
        // A reserved suffix is a human's decision; a rule never writes it.
        if policy.owns(&name) {
            desired.insert(name, ("rule", label.clone()));
        }
    }
    desired
}
