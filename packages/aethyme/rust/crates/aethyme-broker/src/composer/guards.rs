//! Changes a text merge must not accept silently.

use super::*;

/// Whether `side` deletes, with nothing put in its place, a run of `base`
/// lines whose non-blank lines (compared without surrounding whitespace)
/// also appear, in order and contiguously, elsewhere in `base`. Which copy
/// went is then a guess the line diff makes, and a line merge would put
/// another side's change inside either copy on whichever one stayed. That
/// holds whether the deletion is half of a move, within this file or into
/// another, or a plain removal, so any concurrent change conflicts.
pub(super) fn deletes_a_twin(base: &[u8], side: &[u8]) -> bool {
    use similar::{DiffOp, TextDiff};

    let base = String::from_utf8_lossy(base);
    let side = String::from_utf8_lossy(side);
    let diff = TextDiff::from_lines(base.as_ref(), side.as_ref());
    let lines: Vec<&str> = (0..)
        .map_while(|index| diff.old_slice(index))
        .map(|line| line.trim())
        .collect();
    // Non-blank base lines, with their positions.
    let content: Vec<(usize, &str)> = lines
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, line)| !line.is_empty())
        .collect();
    diff.ops().iter().any(|op| {
        let DiffOp::Delete {
            old_index, old_len, ..
        } = *op
        else {
            return false;
        };
        let deleted: Vec<usize> = (0..content.len())
            .filter(|&at| (old_index..old_index + old_len).contains(&content[at].0))
            .collect();
        let (Some(&first), Some(&last)) = (deleted.first(), deleted.last()) else {
            return false;
        };
        let run: Vec<&str> = content[first..=last]
            .iter()
            .map(|(_, line)| *line)
            .collect();
        content
            .windows(run.len())
            .enumerate()
            .any(|(start, window)| {
                start != first && window.iter().map(|(_, line)| *line).eq(run.iter().copied())
            })
    })
}

/// Whether `side` moves a block of `base`: [`MOVE_WINDOW`] consecutive
/// non-blank lines (compared without surrounding whitespace) that the line
/// diff deletes in one place and inserts in another. A line merge pairs a
/// moved block with nothing, so another side's edit inside it either
/// conflicts or, when the block has an identical twin, lands on the wrong
/// copy.
pub(super) fn moves_a_block(base: &[u8], side: &[u8]) -> bool {
    use similar::{ChangeTag, TextDiff};

    let base = String::from_utf8_lossy(base);
    let side = String::from_utf8_lossy(side);
    let diff = TextDiff::from_lines(base.as_ref(), side.as_ref());
    let mut deleted: Vec<Vec<String>> = Vec::new();
    let mut inserted: Vec<Vec<String>> = Vec::new();
    let mut last = ChangeTag::Equal;
    for change in diff.iter_all_changes() {
        let tag = change.tag();
        let line = change.value().trim().to_string();
        let runs = match tag {
            ChangeTag::Equal => {
                last = tag;
                continue;
            }
            ChangeTag::Delete => &mut deleted,
            ChangeTag::Insert => &mut inserted,
        };
        if tag != last || runs.is_empty() {
            runs.push(Vec::new());
        }
        last = tag;
        if !line.is_empty() {
            runs.last_mut().expect("pushed above").push(line);
        }
    }
    let windows: HashSet<&[String]> = inserted
        .iter()
        .flat_map(|run| run.windows(MOVE_WINDOW))
        .collect();
    deleted
        .iter()
        .flat_map(|run| run.windows(MOVE_WINDOW))
        .any(|window| windows.contains(window))
}
