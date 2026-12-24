//! Finding the earliest secret.

use super::*;

/// The cut must be at the earliest marker in the *text*, not at whichever
/// marker happens to come first in a list: ordering by the list published
/// everything that appeared before the matched one.
pub(super) fn earliest_secret(text: &str) -> Option<usize> {
    let lower = text.to_ascii_lowercase();
    let assignment = ASSIGNMENT_MARKERS
        .iter()
        .filter_map(|marker| lower.find(marker));
    let value = VALUE_PREFIXES.iter().flat_map(|prefix| {
        text.match_indices(prefix)
            .map(|(index, _)| index)
            .filter(|&index| at_token_boundary(text, index))
    });
    let (compact, source_offsets) = compact_marker_separators(text);
    // ASCII lowercasing keeps every byte offset, so `source_offsets` indexes
    // both. Value prefixes stay case-sensitive, as in the uncompacted search:
    // `SK-1234` is a ticket key, not a key.
    let compact_lower = compact.to_ascii_lowercase();
    let split_assignment = ASSIGNMENT_MARKERS.iter().flat_map(|marker| {
        let normalized_marker: String = marker
            .chars()
            .filter(|character| !character.is_whitespace())
            .map(|character| character.to_ascii_lowercase())
            .collect();
        compact_lower
            .match_indices(&normalized_marker)
            .filter_map(|(index, _)| {
                let marker_end = index + normalized_marker.len();
                if marker.ends_with(' ') {
                    let source_end = source_offsets.get(marker_end - 1).copied()? + 1;
                    let source_after = source_offsets
                        .get(marker_end)
                        .copied()
                        .unwrap_or(text.len());
                    if !text
                        .get(source_end..source_after)?
                        .chars()
                        .any(is_marker_separator)
                    {
                        return None;
                    }
                }
                source_offsets.get(index).copied()
            })
            .collect::<Vec<_>>()
    });
    let split_value = VALUE_PREFIXES.iter().flat_map(|prefix| {
        compact
            .match_indices(prefix)
            .filter_map(|(index, _)| {
                source_offsets
                    .get(index)
                    .copied()
                    .filter(|&index| at_token_boundary(text, index))
            })
            .collect::<Vec<_>>()
    });
    assignment
        .chain(split_assignment)
        .chain(value)
        .chain(split_value)
        .chain(private_key_block(&lower))
        .chain(sized_value(text))
        .chain(colon_assignment(&lower))
        .chain(upper_snake_key_assignment(text))
        .chain(opaque_line(text))
        .min()
}
