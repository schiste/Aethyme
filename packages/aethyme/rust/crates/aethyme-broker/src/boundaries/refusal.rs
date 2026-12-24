//! The refusal message.

use super::*;

impl BoundaryFinding {
    /// The message a refused push or a failed check prints.
    pub fn refusal_message(&self, policy: &BoundaryPolicy) -> String {
        if self.status == BoundaryStatus::Unknown {
            return format!(
                "the change could not be measured against [review.boundaries] in error mode: {}",
                printable(&self.reason)
            );
        }
        let mut lines = vec![format!(
            "this pull request crosses a [review.boundaries] boundary: it touches {}.",
            self.groups_touched.join(" and ")
        )];
        for (group, paths) in &self.examples {
            let paths: Vec<String> = paths.iter().map(|path| printable(path)).collect();
            lines.push(format!("  {group}: {}", paths.join(", ")));
        }
        let combos: Vec<String> = policy
            .allow
            .iter()
            .map(|set| format!("[{}]", set.join(", ")))
            .collect();
        lines.push(if combos.is_empty() {
            "Only one group may change per pull request (no `allow` combinations are configured)."
                .to_string()
        } else {
            format!(
                "Allowed together: {}; otherwise one group per pull request.",
                combos.join(", ")
            )
        });
        lines.push(
            "Split the change into one pull request per group (for example, one session and \
             branch per group, the dependent one stacked with `--stack-on`)."
                .to_string(),
        );
        let label = policy
            .exempt_labels
            .first()
            .map(|label| format!("label the pull request `{}`, or ", printable(label)))
            .unwrap_or_default();
        lines.push(format!(
            "To exempt this change, {label}add a `Boundary-Exempt: <reason>` trailer to a \
             commit. The exemption is recorded and shown on the pull request."
        ));
        lines.join("\n")
    }
}

/// Text from the change (a path, a trailer reason) made safe to print in a
/// pull request comment: no markup, no mention, no line break, bounded.
pub(super) fn inert(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || "`@<>[]()|*_~\\".contains(c) {
                ' '
            } else {
                c
            }
        })
        .take(120)
        .collect()
}

/// Text from the change (a path, a trailer reason) made safe to print on a
/// terminal or into CI output: control characters (escape sequences, line
/// breaks, carriage returns) become spaces and the length is bounded. Unlike
/// [`inert`] it keeps markup characters, which are harmless outside a pull
/// request comment.
pub fn printable(text: &str) -> String {
    const LIMIT: usize = 200;
    let mut cleaned: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(LIMIT + 1)
        .collect();
    if cleaned.chars().count() > LIMIT {
        cleaned = cleaned.chars().take(LIMIT).collect();
        cleaned.push('…');
    }
    cleaned
}
