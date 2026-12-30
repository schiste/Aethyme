//! How close the best passage of a file is to a text.

use std::io::Read;
use std::path::Path;

use super::{Vector, add_token, cosine, for_each_token, vectors::DIMENSIONS};

/// Lines of one passage, and lines between the starts of two.
const PASSAGE_LINES: usize = 40;
const STEP_LINES: usize = 30;
/// Bytes of a passage the model reads.
const MAX_PASSAGE_BYTES: usize = 3000;
/// Bytes of a file the model reads.
const MAX_FILE_BYTES: u64 = 400_000;

/// The similarity of the passage of `path` closest to `wanted`. Each passage
/// starts with the path, which often names the subject.
/// `None` when the file cannot be read.
pub(super) fn best_similarity(root: &Path, path: &str, wanted: &Vector) -> Option<f64> {
    let mut bytes = Vec::new();
    let read = std::fs::File::open(root.join(path))
        .and_then(|file| file.take(MAX_FILE_BYTES).read_to_end(&mut bytes));
    if read.is_err() {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut name: Vector = [0; DIMENSIONS];
    for_each_token(path, |token| add_token(&mut name, token));
    // Passages overlap, so each line is summed once and the sums are added.
    let lines = text
        .lines()
        .map(|line| {
            let mut end = line.len().min(MAX_PASSAGE_BYTES);
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            let mut sum: Vector = [0; DIMENSIONS];
            for_each_token(&line[..end], |token| add_token(&mut sum, token));
            (end + 1, sum)
        })
        .collect::<Vec<_>>();
    (0..lines.len().max(1))
        .step_by(STEP_LINES)
        .map(|start| {
            let mut passage = name;
            let mut size = 0;
            for (bytes, line) in lines.iter().skip(start).take(PASSAGE_LINES) {
                size += bytes;
                if size > MAX_PASSAGE_BYTES + 1 {
                    break;
                }
                passage.iter_mut().zip(line).for_each(|(sum, x)| *sum += x);
            }
            cosine(&passage, wanted)
        })
        .reduce(f64::max)
}
