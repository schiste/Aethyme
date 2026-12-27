//! Refusing undefined labels.

use super::*;

/// Refuse a labelled write naming a label the repository does not define.
///
/// Refusing is the whole point: the caller runs this before anything is
/// journaled, queued or sent, so "was the issue created?" has exactly one
/// answer -- which the message states outright rather than leaving to be
/// inferred (#184).
pub(super) fn refuse_undefined_labels(
    args: &[String],
    repository: &str,
    cwd: &Path,
) -> Result<(), BrokerOpError> {
    let requested = gh_requested_labels(args);
    if requested.is_empty() {
        return Ok(());
    }
    let Some(vocabulary) = github_label_vocabulary(repository, cwd) else {
        return Ok(());
    };
    // GitHub matches label names without regard to case, so refusing on case
    // alone would reject a name the command was going to apply.
    let unknown = requested
        .iter()
        .filter(|name| {
            !vocabulary
                .iter()
                .any(|known| known.eq_ignore_ascii_case(name))
        })
        .map(|name| format!("{name:?}"))
        .collect::<Vec<_>>();
    if unknown.is_empty() {
        return Ok(());
    }
    let noun = if unknown.len() == 1 {
        "label"
    } else {
        "labels"
    };
    let unknown = unknown.join(", ");
    let mut defined = vocabulary;
    defined.sort();
    let remainder = defined.len().saturating_sub(LABEL_VOCABULARY_PREVIEW);
    let defined = if defined.is_empty() {
        "it defines none".to_string()
    } else {
        let listed = defined
            .iter()
            .take(LABEL_VOCABULARY_PREVIEW)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        match remainder {
            0 => listed,
            more => format!("{listed}, and {more} more"),
        }
    };
    Err(BrokerOpError::InvalidCoordinatedOperation {
        reason: format!(
            "{repository} does not define the {noun} {unknown}, and `gh` resolves labels before it \
             creates anything -- so nothing was sent and nothing was created. Labels defined \
             there: {defined}"
        ),
    })
}
