//! Which labels and comments the projection owns.

use super::*;

impl PrProjectionPolicy {
    /// Keep the broker's hands off the labels a human applies to exempt a
    /// change from `[review.boundaries]`. An exempt label under `label_prefix`
    /// would otherwise read as an unrecognised label of the broker's own and be
    /// removed on the next tick, erasing the only record of the exemption.
    pub fn reserve_boundary_exemptions(&mut self, boundaries: Option<&crate::BoundaryPolicy>) {
        for label in boundaries.iter().flat_map(|policy| &policy.exempt_labels) {
            if let Some(suffix) = label.strip_prefix(&self.label_prefix) {
                self.protected_labels.insert(suffix.to_string());
            }
        }
    }

    pub(super) fn owns(&self, label: &str) -> bool {
        let suffix = label.trim_start_matches(&self.label_prefix as &str);
        label.starts_with(&self.label_prefix)
            && !self.reserved.contains(suffix)
            && !self.protected_labels.contains(suffix)
    }

    pub(super) fn label(&self, kind: &str, value: &str) -> String {
        format!("{}{kind}:{value}", self.label_prefix)
    }
}
