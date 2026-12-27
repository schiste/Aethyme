//! Rendering the one comment the projection keeps.

use super::*;

/// The body of the owned comment.
///
/// A pure function of the record, with everything ordered deterministically, so
/// that re-rendering an unchanged record produces an identical string and
/// [`project`] emits no write. Sorting is not cosmetic here -- it is what makes
/// the idempotence claim true.
pub fn render_comment(projection: &ReviewProjection) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{COMMENT_MARKER}");
    let _ = writeln!(out, "### Aethyme review");
    let _ = writeln!(out);

    if projection.reviews.is_empty() {
        let _ = writeln!(out, "No review dimensions apply to this change.");
    } else {
        for review in &projection.reviews {
            let _ = write!(
                out,
                "- {} **{}** — {}",
                review.state.icon(),
                review.review_type,
                review.state.as_str()
            );
            match &review.detail {
                Some(detail) => {
                    let _ = writeln!(out, " ({detail})");
                }
                None => {
                    let _ = writeln!(out);
                }
            }
        }
    }

    if let Some(change) = &projection.change {
        out.push('\n');
        out.push_str(&crate::change_summary_line(change));
        out.push('\n');
        if let Some(boundary) = change.boundary.as_ref().filter(|b| b.is_reportable()) {
            out.push('\n');
            out.push_str(&boundary.summary_line());
            out.push('\n');
        }
    }

    let classification = &projection.classification;
    if !classification.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "**Declared by the author**");
        for (label, values) in [
            ("Area", &classification.areas),
            ("Surface", &classification.surfaces),
        ] {
            if !values.is_empty() {
                let joined = values.iter().cloned().collect::<Vec<_>>().join(", ");
                let _ = writeln!(out, "- {label}: {joined}");
            }
        }
        if let Some(risk) = &classification.risk {
            let _ = writeln!(out, "- Risk: {risk}");
        }
    }

    if !projection.conflicts.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "**Declaration does not match the diff**");
        for conflict in &projection.conflicts {
            let _ = writeln!(
                out,
                "- `{}` declared, but the change touches {}",
                conflict.declared_area,
                conflict
                    .contradicted_by
                    .iter()
                    .map(|path| format!("`{path}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        // Stated explicitly because the natural reading of a mismatch is that
        // the review was skipped. It never is -- the union rule guarantees it.
        let _ = writeln!(out);
        let _ = writeln!(out, "A declaration can add a review; it never removes one.");
    }

    if let Some(head) = &projection.head {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "<sub>For commit `{head}`. Maintained by Aethyme.</sub>"
        );
    }

    if let Some(report) = &projection.quality_report {
        let _ = writeln!(out);
        out.push_str(&crate::render_quality_report(report));
    }

    out
}
